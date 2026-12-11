//! Checking's independent interpretation of captured v1 request and continuation evidence.

use super::*;

const API_VERSION: &str = "2026-12-01";

fn identity(kind: &ObservationKind) -> Option<(String, String)> {
    match kind {
        ObservationKind::Rows { data_source } => Some((
            format!("/v1/data_sources/{data_source}/query"),
            format!("rows:{data_source}"),
        )),
        ObservationKind::Property {
            data_source,
            page,
            property,
        } => Some((
            format!("/v1/pages/{page}/properties/{property}"),
            format!("property:{data_source}:{page}:{property}"),
        )),
        _ => None,
    }
}

fn page_size(value: &str) -> Option<usize> {
    let size = value.parse::<usize>().ok()?;
    ((1..=100).contains(&size) && value == size.to_string()).then_some(size)
}

fn request(
    receipt: &ObservationReceipt,
    properties: &BTreeMap<String, SourceProperty>,
    cursor: Option<&str>,
) -> Option<usize> {
    let request = &receipt.request;
    if receipt.response.status != 200
        || request.headers.len() != 1
        || request.headers.get("Notion-Version").map(String::as_str) != Some(API_VERSION)
        || request.path != identity(&receipt.kind)?.0
    {
        return None;
    }
    match &receipt.kind {
        ObservationKind::Rows { .. } => {
            if request.method != "POST" || request.query.len() != 1 {
                return None;
            }
            let projection = request.query.get("filter_properties")?;
            let distinct: BTreeSet<_> = projection.iter().collect();
            if distinct.len() != projection.len() || distinct != properties.keys().collect() {
                return None;
            }
            let body = request.body.as_ref()?.as_object()?;
            if body.len() != 3 + usize::from(cursor.is_some())
                || body.get("result_type").and_then(Value::as_str) != Some("page")
                || body.get("archive_status").and_then(Value::as_str) != Some("active")
                || body.get("start_cursor").and_then(Value::as_str) != cursor
                || cursor.is_none() && body.contains_key("start_cursor")
            {
                return None;
            }
            let size = body.get("page_size")?.as_u64()?;
            (1..=100).contains(&size).then_some(size as usize)
        }
        ObservationKind::Property { .. } => {
            if request.method != "GET"
                || request.body.is_some()
                || request.query.len() != 1 + usize::from(cursor.is_some())
            {
                return None;
            }
            match (cursor, request.query.get("start_cursor")) {
                (None, None) => {}
                (Some(cursor), Some(values)) if values.len() == 1 && values[0] == cursor => {}
                _ => return None,
            }
            let sizes = request.query.get("page_size")?;
            if sizes.len() != 1 {
                return None;
            }
            page_size(&sizes[0])
        }
        _ => None,
    }
}

pub(super) fn complete(
    receipts: &[&ObservationReceipt],
    bodies: &BTreeMap<String, Value>,
    version: &str,
    properties: &BTreeMap<String, SourceProperty>,
) -> bool {
    if receipts.is_empty() || version != API_VERSION {
        return false;
    }
    let mut ordered = receipts.to_vec();
    ordered.sort_by_key(|r| {
        r.enumeration
            .as_ref()
            .map(|e| e.ordinal)
            .unwrap_or(u32::MAX)
    });
    let Some(binding) = identity(&ordered[0].kind) else {
        return false;
    };
    let mut cursor = None;
    let mut cursors = BTreeSet::new();
    let mut row_ids = BTreeSet::new();
    for (index, receipt) in ordered.iter().enumerate() {
        let Some(enumeration) = &receipt.enumeration else {
            return false;
        };
        let Some(size) = request(receipt, properties, cursor) else {
            return false;
        };
        let more = index + 1 < ordered.len();
        if identity(&receipt.kind).as_ref() != Some(&binding)
            || enumeration.series != binding.1
            || enumeration.ordinal as usize != index
            || enumeration.has_more != more
            || enumeration.next_receipt.as_deref() != ordered.get(index + 1).map(|r| r.id.as_str())
        {
            return false;
        }
        let Some(body) = bodies.get(&receipt.id) else {
            return false;
        };
        if body
            .get("request_status")
            .is_some_and(|s| s.get("type").and_then(Value::as_str) != Some("complete"))
        {
            return false;
        }
        if body.get("object").and_then(Value::as_str) != Some("list") {
            return ordered.len() == 1
                && !more
                && matches!(&receipt.kind,
                ObservationKind::Property { property, .. } if body.get("object").and_then(Value::as_str) == Some("property_item")
                    && body.get("id").and_then(Value::as_str) == Some(property)
                    && properties.get(property).is_some_and(|p| body.get("type").and_then(Value::as_str) == Some(&p.kind)))
                && body.get("next_cursor").is_none_or(Value::is_null)
                && body
                    .get("has_more")
                    .is_none_or(|v| v.as_bool() == Some(false));
        }
        let Some(values) = body.get("results").and_then(Value::as_array) else {
            return false;
        };
        if body.get("has_more").and_then(Value::as_bool) != Some(more) || values.len() > size {
            return false;
        }
        for value in values {
            match &receipt.kind {
                ObservationKind::Rows { data_source } => {
                    let Some(id) = value
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    else {
                        return false;
                    };
                    if !row_ids.insert(id)
                        || value.get("object").and_then(Value::as_str) != Some("page")
                        || value
                            .pointer("/parent/data_source_id")
                            .and_then(Value::as_str)
                            != Some(data_source)
                    {
                        return false;
                    }
                }
                ObservationKind::Property { property, .. } => {
                    if value.get("id").and_then(Value::as_str) != Some(property)
                        || properties.get(property).is_none_or(|p| {
                            value.get("type").and_then(Value::as_str) != Some(&p.kind)
                        })
                    {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        if more {
            let Some(next) = body.get("next_cursor").and_then(Value::as_str) else {
                return false;
            };
            if !next
                .strip_prefix("sha256:")
                .is_some_and(|hash| hash.parse::<Digest>().is_ok())
                || !cursors.insert(next)
            {
                return false;
            }
            cursor = Some(next);
        } else if body.get("next_cursor") != Some(&Value::Null) {
            return false;
        }
    }
    true
}
