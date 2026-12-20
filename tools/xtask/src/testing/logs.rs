//! Direct gRPC reads for deployment acceptance. Keep raw records in memory and
//! never interpret bytes as text or send them to the operator's terminal.
use crate::dev::RpcClient;
use anyhow::{Context as _, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub(super) fn sources(client: &RpcClient) -> Result<Vec<Value>> {
    // The source API fixes its page size and does not accept a limit.
    let mut all = Vec::new();
    let mut after = String::new();
    let mut seen = BTreeSet::new();
    loop {
        let page = client.call("DebugLogsService/ListLogSources", &json!({"afterId":after}))?;
        let batch = items(&page, "sources")?;
        all.extend_from_slice(batch);
        let Some(next) = page["nextAfterId"].as_str().filter(|s| !s.is_empty()) else {
            return Ok(all);
        };
        ensure!(
            batch.last().is_some_and(|s| s["id"] == next) && seen.insert(next.to_owned()),
            "invalid log source cursor"
        );
        next.clone_into(&mut after);
    }
}

fn items<'a>(page: &'a Value, key: &str) -> Result<&'a [Value]> {
    page.get(key).map_or_else(
        || Ok(&[] as &[Value]),
        |value| {
            value
                .as_array()
                .map(Vec::as_slice)
                .context("invalid debug response list")
        },
    )
}

// Protobuf JSON represents int64 as decimal strings and omits zero values.
fn cursor(value: &Value, key: &str) -> Result<i64> {
    match value.get(key) {
        None => Some(0),
        Some(Value::String(s)) => s.parse().ok(),
        Some(n) => n.as_i64(),
    }
    .filter(|n| *n >= 0)
    .context("invalid debug log cursor")
}

fn read(client: &RpcClient, id: &str, after: i64) -> Result<Value> {
    client.call(
        "DebugLogsService/ReadLogs",
        &json!({"sourceId":id,"after":after.to_string()}),
    )
}

pub(super) fn start_cursor(client: &RpcClient) -> Result<i64> {
    // Every source filter reports the global high-water mark. Before creating
    // this fixture, avoid downloading or scanning older unrelated log data.
    let page = read(client, &uuid::Uuid::new_v4().to_string(), 0)?;
    Ok(cursor(&page, "highWaterCursor")?.max(cursor(&page, "expiredThroughCursor")?))
}

pub(super) fn download(client: &RpcClient, id: &str, after: i64) -> Result<Vec<u8>> {
    collect(id, after, |position| read(client, id, position))
}

fn collect(
    id: &str,
    mut after: i64,
    mut fetch: impl FnMut(i64) -> Result<Value>,
) -> Result<Vec<u8>> {
    ensure!(!id.is_empty(), "empty log source");
    let mut bytes = Vec::new();
    let mut end = None;
    loop {
        let page = fetch(after)?;
        let through = *end.get_or_insert(cursor(&page, "highWaterCursor")?);
        let next = cursor(&page, "nextCursor")?;
        ensure!(
            cursor(&page, "expiredThroughCursor")? <= after,
            "debug records expired during download"
        );
        let mut prior = after;
        for entry in items(&page, "entries")? {
            let position = cursor(entry, "cursor")?;
            ensure!(
                position > prior && position <= next,
                "invalid log entry order"
            );
            prior = position;
            if position > through {
                continue;
            }
            let record = &entry["record"];
            ensure!(record["source"]["id"] == id, "unexpected log source");
            if let Some(data) = record.get("data") {
                let payload = data.as_str().context("invalid log record")?;
                STANDARD
                    .decode_vec(payload, &mut bytes)
                    .context("invalid log data encoding")?;
                ensure!(bytes.len() <= 1024 * 1024, "debug fixture exceeds 1 MiB");
            }
        }
        if next >= through {
            return Ok(bytes);
        }
        // Empty pages are legal, because filtering follows the bounded scan.
        ensure!(
            next > after,
            "log download stopped before the snapshot boundary"
        );
        after = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn entry(position: i64, source: &str, data: &[u8]) -> Value {
        json!({"cursor":position.to_string(),"record":{"source":{"id":source},"data":STANDARD.encode(data)}})
    }

    #[test]
    fn download_preserves_binary_duplicates_and_stops_at_the_first_snapshot() -> Result<()> {
        let actual = collect("selected", 5, |after| {
            Ok(match after {
                5 => {
                    json!({"highWaterCursor":"11","nextCursor":"7","entries":[entry(6,"selected",b"same\nsame\n")]})
                }
                7 => json!({"highWaterCursor":"12","nextCursor":"9"}),
                9 => json!({"highWaterCursor":"12","nextCursor":"12","entries":[
                entry(10,"selected",b"\x1b[2J\0\xff"),entry(11,"selected",b"tail"),entry(12,"selected",b"later")]}),
                _ => anyhow::bail!("unexpected log cursor"),
            })
        })?;
        assert_eq!(actual, b"same\nsame\n\x1b[2J\0\xfftail");
        assert!(collect("selected", 0, |_| Ok(json!({})))?.is_empty());
        Ok(())
    }

    #[test]
    fn expired_malformed_or_foreign_logs_cannot_pass() {
        for page in [
            json!({"highWaterCursor":"9","nextCursor":"8"}),
            json!({"highWaterCursor":"9","nextCursor":"9","expiredThroughCursor":"9"}),
            json!({"highWaterCursor":"9","nextCursor":"9","entries":[entry(9,"other",b"private")]}),
            json!({"highWaterCursor":"9","nextCursor":"9","entries":[entry(8,"selected",b"duplicate")]}),
            json!({"highWaterCursor":"9","nextCursor":"9","entries":[{"cursor":"9","record":{"source":{"id":"selected"},"data":"!"}}]}),
            json!({"highWaterCursor":"invalid","nextCursor":"9"}),
        ] {
            assert!(collect("selected", 8, |_| Ok(page.clone())).is_err());
        }
    }
}
