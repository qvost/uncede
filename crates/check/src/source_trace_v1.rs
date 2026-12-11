//! Interpret retained native request chains. No collector summaries supply answers.

use super::*;

const MAX_RECEIPTS: usize = 640;

pub(super) fn queries(
    store: &ObjectStore,
    source: &SourceData,
    trace: &SourceTraceEvidence,
) -> Result<Vec<SourceValue>> {
    ensure!(
        trace.format_version == FORMAT_VERSION
            && trace.origin == EvidenceOrigin::Native
            && trace.contract.is_some()
            && !trace.obligation.is_empty()
            && trace
                .assumptions
                .iter()
                .all(|a| !a.to_ascii_lowercase().contains("synthetic")),
        "v1 trace is not admitted contract-bound native evidence"
    );
    ensure!(
        !trace.steps.is_empty()
            && trace.steps.len() <= 128
            && !trace.observations.is_empty()
            && trace.observations.len() <= MAX_RECEIPTS,
        "v1 native trace exceeds its declared step or receipt bounds"
    );
    let mut groups = BTreeMap::<usize, Vec<&ObservationReceipt>>::new();
    let mut bodies = BTreeMap::new();
    let mut ids = BTreeSet::new();
    let mut previous_step = 0;
    let mut previous_time = source.manifest.interval.finished_ms;
    for receipt in &trace.observations {
        ensure!(
            !receipt.id.is_empty() && ids.insert(&receipt.id),
            "native trace receipt IDs are empty or duplicate"
        );
        let ObservationKind::SourceTrace {
            trace: binding,
            step,
        } = &receipt.kind
        else {
            bail!("native trace receipt has the wrong observation kind");
        };
        ensure!(
            binding == &trace.obligation && *step < trace.steps.len() && *step >= previous_step,
            "native receipt trace/step binding or order is wrong"
        );
        previous_step = *step;
        ensure!(
            receipt.observed_ms >= previous_time,
            "native receipt times are not monotonic after capture"
        );
        previous_time = receipt.observed_ms;
        ensure!((200..300).contains(&receipt.response.status)
            && receipt.transformations.iter().all(|t| matches!(t.as_str(),
                "Response JSON re-encoded with named transport redactions; original byte equality is not claimed"
                | "Opaque pagination cursors replaced by sha256 commitments; continuation bytes are not retained"
                | "Redacted continuation metadata from a response header"
                | "redacted sensitive metadata at /next_cursor"
                | "redacted sensitive metadata at /property_item/next_url")),
            "native trace response failed or declares unreviewed transformations");
        for header in receipt
            .request
            .headers
            .keys()
            .chain(receipt.response.headers.keys())
        {
            ensure!(
                !matches!(
                    header.to_ascii_lowercase().as_str(),
                    "authorization" | "cookie" | "set-cookie" | "proxy-authorization"
                ),
                "native trace contains credential-bearing headers"
            );
        }
        let versions: Vec<_> = receipt
            .request
            .headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("Notion-Version"))
            .collect();
        ensure!(
            versions.len() == 1 && versions[0].1 == &source.manifest.api_version,
            "native trace request version does not match captured source semantics"
        );
        bodies.insert(
            receipt.id.clone(),
            store.read_json::<Value>(&receipt.response.body)?,
        );
        groups.entry(*step).or_default().push(receipt);
    }
    let mut values = Vec::new();
    for (index, step) in trace.steps.iter().enumerate() {
        let receipts = groups.get(&index).context("native step receipt absent")?;
        match step {
            TraceStep::Query {
                query: Query::RecordExists { record },
            } => {
                admitted_record(source, record)?;
                ensure!(receipts.len() == 1, "existence query has extra receipts");
                let receipt = receipts[0];
                let body = &bodies[&receipt.id];
                ensure!(
                    receipt.request.method == "GET"
                        && receipt.request.body.is_none()
                        && receipt.request.query.is_empty()
                        && receipt.enumeration.is_none()
                        && receipt.request.path == format!("/v1/pages/{}", record.id)
                        && body.get("object").and_then(Value::as_str) == Some("page")
                        && body.get("in_trash").and_then(Value::as_bool) != Some(true)
                        && body.get("archived").and_then(Value::as_bool) != Some(true)
                        && body.get("id").and_then(Value::as_str) == Some(record.id.as_str())
                        && body
                            .pointer("/parent/data_source_id")
                            .and_then(Value::as_str)
                            == Some(record.data_source.as_str()),
                    "native existence receipt binding mismatch"
                );
                values.push(SourceValue::Scalar(Value::Bool(true)));
            }
            TraceStep::Query { query } => {
                let (record, property, reference) = match query {
                    Query::Field { record, property } => (record, property, false),
                    Query::Reference { record, property } => (record, property, true),
                    Query::RecordExists { .. } => unreachable!(),
                };
                let table = admitted_record(source, record)?;
                let schema = table
                    .properties
                    .get(property)
                    .context("native query schema absent")?;
                ensure!(
                    reference == (schema.kind == "relation"),
                    "native query kind disagrees with source schema"
                );
                let value = property_value(receipts, &bodies, record, schema)?;
                validate_targets(source, &value)?;
                values.push(value);
            }
            TraceStep::Edit { edit } => {
                let (record, property) = match edit {
                    Edit::SetField {
                        record, property, ..
                    }
                    | Edit::SetReferences {
                        record, property, ..
                    } => (record, property),
                    Edit::SetReference { .. } => {
                        bail!("v1 trace contains a legacy scalar-reference edit")
                    }
                };
                let table = admitted_record(source, record)?;
                let schema = table
                    .properties
                    .get(property)
                    .context("native edit schema absent")?;
                match edit {
                    Edit::SetReferences { targets, .. } => {
                        ensure!(
                            schema.kind == "relation"
                                && targets.len() <= crate::references::MAX_TARGETS,
                            "native reference edit exceeds its schema or target bound"
                        );
                        for target in targets {
                            ensure!(
                                schema.target.as_ref() == Some(&target.data_source),
                                "reference edit targets a different source"
                            );
                            admitted_record(source, target)?;
                        }
                    }
                    Edit::SetField { .. } => ensure!(
                        matches!(
                            schema.kind.as_str(),
                            "title" | "rich_text" | "number" | "checkbox"
                        ),
                        "native scalar edit is outside the admitted family"
                    ),
                    Edit::SetReference { .. } => unreachable!(),
                }
                let receipt = receipts[0];
                let body = &bodies[&receipt.id];
                ensure!(
                    receipt.request.method == "PATCH"
                        && body.get("object").and_then(Value::as_str) == Some("page")
                        && body.get("in_trash").and_then(Value::as_bool) != Some(true)
                        && body.get("archived").and_then(Value::as_bool) != Some(true)
                        && receipt.request.query.is_empty()
                        && receipt.enumeration.is_none()
                        && receipt.request.path == format!("/v1/pages/{}", record.id)
                        && body.get("id").and_then(Value::as_str) == Some(record.id.as_str())
                        && body
                            .pointer("/parent/data_source_id")
                            .and_then(Value::as_str)
                            == Some(record.data_source.as_str()),
                    "native edit receipt binding mismatch"
                );
                let request = receipt
                    .request
                    .body
                    .as_ref()
                    .and_then(Value::as_object)
                    .context("native edit body absent")?;
                ensure!(
                    request.len() == 1 && request.contains_key("properties"),
                    "native edit request includes undeclared effects"
                );
                let updates = request["properties"]
                    .as_object()
                    .context("native edit properties absent")?;
                ensure!(
                    updates.len() == 1,
                    "native edit must change exactly its declared property"
                );
                let (key, requested) = updates
                    .iter()
                    .next()
                    .context("native property update absent")?;
                let matching: Vec<_> = table
                    .properties
                    .values()
                    .filter(|p| &p.id == key || &p.name == key)
                    .collect();
                ensure!(
                    matching.len() == 1 && matching[0].id == *property,
                    "native edit updates a different or ambiguous property"
                );
                ensure!(
                    edit_matches(
                        edit,
                        &request_edit_value(requested, schema, BehaviorProfile::RefListV1)?
                    ),
                    "native request payload differs from the declared edit"
                );
                let properties: Vec<_> = body
                    .get("properties")
                    .and_then(Value::as_object)
                    .context("native edit properties absent")?
                    .values()
                    .filter(|p| p.get("id").and_then(Value::as_str) == Some(property.as_str()))
                    .collect();
                ensure!(
                    properties.len() == 1,
                    "native edit response omitted or duplicated the property identity"
                );
                let inline = parse_field(properties[0], schema);
                let observed = if receipts.len() > 1 {
                    ensure!(
                        schema.kind == "relation",
                        "scalar edit has undeclared follow-up reads"
                    );
                    let complete = property_value(&receipts[1..], &bodies, record, schema)?;
                    let SourceValue::References(targets) = &complete else {
                        bail!("relation read was not interpretable")
                    };
                    let partial = match &inline.value {
                        Some(SourceValue::References(targets)) => targets,
                        _ => inline
                            .partial_reference_members
                            .as_ref()
                            .context("edit response has no valid partial relation")?,
                    };
                    let full: BTreeSet<_> = targets.iter().collect();
                    let partial: BTreeSet<_> = partial.iter().collect();
                    ensure!(
                        partial.is_subset(&full) && (inline.value.is_none() || partial == full),
                        "native edit response and paginated relation reads disagree"
                    );
                    complete
                } else {
                    inline
                        .value
                        .context("native edit response is incomplete or uninterpretable")?
                };
                validate_targets(source, &observed)?;
                ensure!(
                    edit_matches(edit, &observed),
                    "native edit response does not establish the declared edit"
                );
            }
        }
    }
    ensure!(!values.is_empty(), "native trace has no observed query");
    Ok(values)
}

fn validate_targets(source: &SourceData, value: &SourceValue) -> Result<()> {
    if let SourceValue::References(targets) = value {
        ensure!(
            targets.len() <= crate::references::MAX_TARGETS,
            "native relation exceeds its declared target bound"
        );
        for target in targets {
            admitted_record(source, target)?;
        }
    }
    Ok(())
}

fn property_value(
    receipts: &[&ObservationReceipt],
    bodies: &BTreeMap<String, Value>,
    record: &RecordRef,
    schema: &SourceProperty,
) -> Result<SourceValue> {
    ensure!(
        !receipts.is_empty() && receipts.len() <= 4,
        "native property chain has an invalid page count"
    );
    let mut items = Vec::new();
    let mut cursor = None::<String>;
    let mut cursors = BTreeSet::new();
    let mut series = None;
    for (index, receipt) in receipts.iter().enumerate() {
        let body = &bodies[&receipt.id];
        ensure!(
            receipt.request.method == "GET"
                && receipt.request.body.is_none()
                && receipt.request.path
                    == format!("/v1/pages/{}/properties/{}", record.id, schema.id),
            "native property request path does not bind its declared identity"
        );
        if body.get("object").and_then(Value::as_str) != Some("list") {
            ensure!(
                receipts.len() == 1
                    && receipt.request.query.is_empty()
                    && receipt.enumeration.is_none(),
                "scalar property query contains undeclared pagination"
            );
            return parse_property_reply(body, schema)
                .value
                .context("native property value is not independently interpretable");
        }
        ensure!(
            receipt
                .request
                .query
                .keys()
                .all(|k| matches!(k.as_str(), "page_size" | "start_cursor"))
                && receipt
                    .request
                    .query
                    .get("page_size")
                    .is_some_and(|v| v == &["25"])
                && receipt.request.query.get("start_cursor").map(Vec::as_slice)
                    == cursor.as_ref().map(std::slice::from_ref),
            "native property cursor request differs from the retained continuation"
        );
        let enumeration = receipt
            .enumeration
            .as_ref()
            .context("native property chain lacks enumeration receipts")?;
        let more = body
            .get("has_more")
            .and_then(Value::as_bool)
            .context("native property completeness absent")?;
        ensure!(
            !enumeration.series.is_empty()
                && enumeration.ordinal as usize == index
                && series.is_none_or(|s| s == &enumeration.series)
                && more == enumeration.has_more
                && more == (index + 1 < receipts.len())
                && enumeration.next_receipt.as_deref()
                    == receipts.get(index + 1).map(|r| r.id.as_str()),
            "native property pagination chain is incomplete or conflicting"
        );
        series = Some(&enumeration.series);
        ensure!(
            body.get("request_status")
                .is_none_or(|s| s.get("type").and_then(Value::as_str) == Some("complete")),
            "native property response declares incomplete processing"
        );
        let values = body
            .get("results")
            .and_then(Value::as_array)
            .context("native property list absent")?;
        ensure!(
            values.len() <= 25,
            "native property page exceeds its requested bound"
        );
        ensure!(
            values
                .iter()
                .all(
                    |item| item.get("id").and_then(Value::as_str) == Some(schema.id.as_str())
                        && item.get("type").and_then(Value::as_str) == Some(schema.kind.as_str())
                ),
            "native property page contains a different property identity or kind"
        );
        items.extend(values.iter().cloned());
        if more {
            let next = body
                .get("next_cursor")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .context("native continuation cursor absent")?;
            ensure!(
                next.strip_prefix("sha256:")
                    .is_some_and(|hash| hash.parse::<Digest>().is_ok())
                    && cursors.insert(next.to_owned()),
                "native continuation commitment is invalid or repeated"
            );
            cursor = Some(next.to_owned());
        } else {
            ensure!(
                body.get("next_cursor").is_none_or(Value::is_null),
                "completed property response retains a continuation"
            );
        }
    }
    // This is an interpretation of individually validated bodies, never a retained native response.
    let interpreted = serde_json::json!({"object":"list","has_more":false,"results":items});
    parse_property_reply(&interpreted, schema)
        .value
        .context("native property chain is not independently interpretable")
}
