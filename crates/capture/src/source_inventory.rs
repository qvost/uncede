//! Bounded row inventories for Capture's disposable source authority and revalidation.
//! This module is not used by Checking or Migration.

use super::*;

fn list(body: &Value, size: usize) -> Result<(&[Value], bool)> {
    ensure!(
        body.get("object").and_then(Value::as_str) == Some("list")
            && body
                .get("request_status")
                .is_none_or(|s| s.get("type").and_then(Value::as_str) == Some("complete")),
        "source row inventory is malformed or has unresolved processing"
    );
    let rows = body
        .get("results")
        .and_then(Value::as_array)
        .context("source row inventory absent")?;
    ensure!(
        rows.len() <= size,
        "source row inventory exceeds its requested page size"
    );
    let more = body
        .get("has_more")
        .and_then(Value::as_bool)
        .context("source row completeness absent")?;
    Ok((rows, more))
}

pub(super) fn captured(
    capture: &SealedCapture,
    source: &str,
    properties: &[String],
) -> Result<Vec<Value>> {
    let mut receipts: Vec<_> = capture
        .manifest
        .observations
        .iter()
        .filter(
            |r| matches!(&r.kind, ObservationKind::Rows { data_source } if data_source == source),
        )
        .collect();
    let bounds = CaptureBounds::default();
    ensure!(
        !receipts.is_empty() && receipts.len() <= bounds.max_pages_per_enumeration as usize,
        "captured source row inventory is absent or exceeds its page bound"
    );
    receipts.sort_by_key(|r| {
        r.enumeration
            .as_ref()
            .map(|e| e.ordinal)
            .unwrap_or(u32::MAX)
    });
    let mut cursor = None::<String>;
    let mut cursors = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut result = Vec::new();
    for (index, receipt) in receipts.iter().enumerate() {
        let request = &receipt.request;
        let projection = request
            .query
            .get("filter_properties")
            .context("source row projection absent")?;
        let projected: BTreeSet<_> = projection.iter().collect();
        let body = request
            .body
            .as_ref()
            .and_then(Value::as_object)
            .context("source row request body absent")?;
        ensure!(
            capture.manifest.api_version == NOTION_API_VERSION
                && receipt.response.status == 200
                && request.method == "POST"
                && request.path == format!("/v1/data_sources/{source}/query")
                && request.headers
                    == BTreeMap::from([("Notion-Version".into(), NOTION_API_VERSION.into())])
                && request.query.len() == 1
                && projected.len() == projection.len()
                && projected == properties.iter().collect()
                && body.len() == 3 + usize::from(cursor.is_some())
                && body.get("result_type").and_then(Value::as_str) == Some("page")
                && body.get("archive_status").and_then(Value::as_str) == Some("active")
                && body.get("start_cursor").and_then(Value::as_str) == cursor.as_deref()
                && (cursor.is_some() || !body.contains_key("start_cursor")),
            "captured source row request identity, projection or continuation differs"
        );
        let size = body
            .get("page_size")
            .and_then(Value::as_u64)
            .filter(|v| (1..=100).contains(v))
            .context("captured source row request size is invalid")?;
        let enumeration = receipt
            .enumeration
            .as_ref()
            .context("captured row chain metadata absent")?;
        let more = index + 1 < receipts.len();
        ensure!(
            enumeration.series == format!("rows:{source}")
                && enumeration.ordinal as usize == index
                && enumeration.has_more == more
                && enumeration.next_receipt.as_deref()
                    == receipts.get(index + 1).map(|r| r.id.as_str()),
            "captured source row chain is incomplete or inconsistent"
        );
        let body: Value = capture.store.read_json(&receipt.response.body)?;
        let (rows, observed_more) = list(&body, size as usize)?;
        ensure!(
            observed_more == more && result.len() + rows.len() <= bounds.max_rows,
            "captured source row completeness or row bound differs"
        );
        for row in rows {
            ensure!(
                ids.insert(page_identity(row, source)?),
                "captured source row identity is repeated"
            );
            result.push(row.clone());
        }
        if more {
            let next = body
                .get("next_cursor")
                .and_then(Value::as_str)
                .context("captured row continuation absent")?;
            ensure!(
                next.strip_prefix("sha256:")
                    .is_some_and(|d| d.parse::<Digest>().is_ok())
                    && cursors.insert(next.to_owned()),
                "captured source row continuation invalid or repeated"
            );
            cursor = Some(next.to_owned());
        } else {
            ensure!(
                body.get("next_cursor") == Some(&Value::Null),
                "captured terminal row continuation is not null"
            );
        }
    }
    Ok(result)
}

pub(super) fn live(
    http: &mut WriteTransport<'_>,
    journal: &SourceJournal,
    source: &str,
    properties: &[String],
    total_rows: &mut usize,
) -> Result<Vec<Value>> {
    let page_limit = http.bounds().max_pages_per_enumeration;
    let row_limit = http.bounds().max_rows;
    let mut cursor = None;
    let mut cursors = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut result = Vec::new();
    for _ in 0..page_limit {
        ensure!(
            *total_rows < row_limit,
            "live source row inventory exhausted its shared row budget"
        );
        let size = 100.min(row_limit - *total_rows);
        let reply = http.row_page(journal, source, properties, size, cursor.as_deref())?;
        ensure!(
            reply.receipt.response.status == 200,
            "live fixture row inventory cannot be read"
        );
        let (rows, more) = list(&reply.body, size)?;
        for row in rows {
            ensure!(
                ids.insert(page_identity(row, source)?),
                "live source row identity is repeated"
            );
            result.push(row.clone());
        }
        *total_rows += rows.len();
        if !more {
            ensure!(
                reply.body.get("next_cursor") == Some(&Value::Null) && reply.next_cursor.is_none(),
                "live terminal source row continuation is not null"
            );
            return Ok(result);
        }
        let next = reply
            .next_cursor
            .filter(|c| !c.is_empty() && c.len() <= 4096)
            .context("live source row continuation absent, malformed or oversized")?;
        ensure!(
            cursors.insert(next.clone()),
            "live source row continuation repeated"
        );
        cursor = Some(next);
    }
    bail!("live source row inventory exhausted its page budget")
}
