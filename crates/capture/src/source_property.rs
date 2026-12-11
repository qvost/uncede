//! Bounded native relation reads used for exact disposable-fixture restoration.

use crate::{
    SealedCapture, source_journal::SourceJournal, uuid_id, write_transport::WriteTransport,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use uncede_artifact::{
    EnumerationReceipt, ObjectStore, ObservationKind, ObservationReceipt, RecordRef,
};

fn targets(items: &[Value], property: Option<&str>) -> Result<Vec<Value>> {
    ensure!(
        items.len() <= 100,
        "relation exceeds the declared 100-target fixture bound"
    );
    let mut seen = BTreeSet::new();
    let mut result = Vec::new();
    for item in items {
        let id = if let Some(property) = property {
            ensure!(
                item.get("id").and_then(Value::as_str) == Some(property)
                    && item.get("type").and_then(Value::as_str) == Some("relation"),
                "relation page contains another property identity or type"
            );
            item.pointer("/relation/id").and_then(Value::as_str)
        } else {
            item.get("id").and_then(Value::as_str)
        }
        .context("relation target identity absent")?;
        ensure!(
            uuid_id(id)? == id && seen.insert(id),
            "duplicate or noncanonical relation target identity"
        );
        result.push(json!({"id":id}));
    }
    Ok(result)
}

pub(crate) fn captured_relation(
    capture: &SealedCapture,
    record: &RecordRef,
    property: &str,
    inline: &Value,
) -> Result<Value> {
    let partial = targets(
        inline
            .get("relation")
            .and_then(Value::as_array)
            .context("inline relation absent")?,
        None,
    )?;
    let complete = inline.get("has_more").and_then(Value::as_bool) == Some(false);
    let mut receipts: Vec<_> = capture
        .manifest
        .observations
        .iter()
        .filter(|r| {
            matches!(&r.kind,
        ObservationKind::Property { data_source, page, property: p }
        if data_source == &record.data_source && page == &record.id && p == property)
        })
        .collect();
    if receipts.is_empty() {
        ensure!(
            complete,
            "captured relation lacks its complete property observations"
        );
        return Ok(json!({"relation":partial}));
    }
    receipts.sort_by_key(|r| {
        r.enumeration
            .as_ref()
            .map(|e| e.ordinal)
            .unwrap_or(u32::MAX)
    });
    let mut items = Vec::new();
    let mut series = None;
    for (index, receipt) in receipts.iter().enumerate() {
        ensure!(
            receipt.response.status == 200,
            "captured relation property read failed"
        );
        let body: Value = capture.store.read_json(&receipt.response.body)?;
        ensure!(
            body.get("object").and_then(Value::as_str) == Some("list")
                && body.get("has_more").and_then(Value::as_bool)
                    == Some(index + 1 < receipts.len()),
            "captured relation pagination is incomplete"
        );
        let enumeration = receipt
            .enumeration
            .as_ref()
            .context("captured relation pagination receipt absent")?;
        ensure!(
            enumeration.ordinal as usize == index
                && !enumeration.series.is_empty()
                && series.is_none_or(|s| s == &enumeration.series)
                && enumeration.has_more == (index + 1 < receipts.len())
                && enumeration.next_receipt.as_deref()
                    == receipts.get(index + 1).map(|r| r.id.as_str()),
            "captured relation pagination chain is inconsistent"
        );
        series = Some(&enumeration.series);
        items.extend(
            body.get("results")
                .and_then(Value::as_array)
                .context("captured property list absent")?
                .iter()
                .cloned(),
        );
    }
    let full = targets(&items, Some(property))?;
    let keys = |values: &[Value]| {
        values
            .iter()
            .map(|v| v["id"].as_str().unwrap().to_owned())
            .collect::<BTreeSet<_>>()
    };
    let partial_keys = keys(&partial);
    let full_keys = keys(&full);
    ensure!(
        partial_keys.is_subset(&full_keys) && (!complete || partial_keys == full_keys),
        "captured inline and complete relation observations disagree"
    );
    Ok(json!({"relation":full}))
}

pub(crate) fn query(
    http: &mut WriteTransport<'_>,
    journal: &SourceJournal,
    record: &RecordRef,
    property: &str,
    list: bool,
) -> Result<Vec<ObservationReceipt>> {
    let mut result = Vec::new();
    let mut cursor = None::<String>;
    let mut cursors = BTreeSet::new();
    loop {
        ensure!(
            result.len() < 4,
            "source property query exceeds its four-page bound"
        );
        let path = format!("/v1/pages/{}/properties/{property}", record.id);
        let reply = if list {
            let mut query = BTreeMap::from([("page_size".into(), vec!["25".into()])]);
            if let Some(cursor) = &cursor {
                query.insert("start_cursor".into(), vec![cursor.clone()]);
            }
            http.paginated_get(journal, "declared-property-page", &path, query)?
        } else {
            http.request(
                journal,
                "declared-query",
                "GET",
                &path,
                BTreeMap::new(),
                None,
            )?
        };
        ensure!(
            reply.receipt.response.status == 200,
            "native property query failed"
        );
        let more = if list {
            ensure!(
                reply.body.get("object").and_then(Value::as_str) == Some("list"),
                "native property query did not return a list"
            );
            let items = reply
                .body
                .get("results")
                .and_then(Value::as_array)
                .context("native property list absent")?;
            ensure!(
                items.len() <= 25,
                "native property page exceeds its requested bound"
            );
            for item in items {
                ensure!(
                    item.get("id").and_then(Value::as_str) == Some(property),
                    "native property list has another identity"
                );
            }
            reply
                .body
                .get("has_more")
                .and_then(Value::as_bool)
                .context("native property completeness absent")?
        } else {
            ensure!(
                reply.body.get("object").and_then(Value::as_str) == Some("property_item")
                    && reply.body.get("id").and_then(Value::as_str) == Some(property),
                "native scalar query has another identity"
            );
            false
        };
        let mut receipt = reply.receipt.step("pending-property-binding", 0);
        if list {
            receipt.enumeration = Some(EnumerationReceipt {
                series: result
                    .first()
                    .map(|r: &ObservationReceipt| r.id.clone())
                    .unwrap_or_else(|| receipt.id.clone()),
                ordinal: result.len() as u32,
                has_more: more,
                next_receipt: None,
            });
        }
        result.push(receipt);
        if !more {
            ensure!(
                reply.next_cursor.is_none(),
                "completed native property retains a continuation"
            );
            break;
        }
        let next = reply
            .next_cursor
            .filter(|s| !s.is_empty() && s.len() <= 4096)
            .context("native continuation cursor absent or oversized")?;
        ensure!(
            cursors.insert(next.clone()),
            "native continuation cursor repeated"
        );
        cursor = Some(next);
    }
    for i in 0..result.len().saturating_sub(1) {
        let next = result[i + 1].id.clone();
        result[i]
            .enumeration
            .as_mut()
            .context("list enumeration absent")?
            .next_receipt = Some(next);
    }
    Ok(result)
}

pub(crate) fn relation_payload(
    store: &ObjectStore,
    receipts: &[ObservationReceipt],
    property: &str,
) -> Result<Value> {
    let mut items = Vec::new();
    for receipt in receipts {
        let body: Value = store.read_json(&receipt.response.body)?;
        items.extend(
            body.get("results")
                .and_then(Value::as_array)
                .context("relation query result absent")?
                .iter()
                .cloned(),
        );
    }
    Ok(json!({"relation":targets(&items, Some(property))?}))
}

pub(crate) fn same_relation(a: &Value, b: &Value) -> Result<bool> {
    let keys = |value: &Value| -> Result<BTreeSet<String>> {
        let items = value
            .get("relation")
            .and_then(Value::as_array)
            .context("relation payload absent")?;
        Ok(targets(items, None)?
            .iter()
            .map(|v| v["id"].as_str().unwrap().to_owned())
            .collect())
    };
    Ok(keys(a)? == keys(b)?)
}

pub(crate) fn inline_agrees(inline: &Value, complete: &Value) -> Result<()> {
    ensure!(
        inline.get("type").and_then(Value::as_str) == Some("relation"),
        "inline relation type changed"
    );
    let partial = targets(
        inline
            .get("relation")
            .and_then(Value::as_array)
            .context("inline relation absent")?,
        None,
    )?;
    let full = targets(
        complete
            .get("relation")
            .and_then(Value::as_array)
            .context("complete relation absent")?,
        None,
    )?;
    let keys = |items: &[Value]| {
        items
            .iter()
            .map(|v| v["id"].as_str().unwrap().to_owned())
            .collect::<BTreeSet<_>>()
    };
    let partial_keys = keys(&partial);
    let full_keys = keys(&full);
    let more = inline
        .get("has_more")
        .and_then(Value::as_bool)
        .context("inline relation completeness absent")?;
    ensure!(
        partial_keys.is_subset(&full_keys) && (more || partial_keys == full_keys),
        "inline and complete native relation reads disagree"
    );
    Ok(())
}
