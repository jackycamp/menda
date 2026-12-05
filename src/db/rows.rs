//! Shared row helpers, size limits, timestamps.

use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Row;
use rusqlite::types::Type;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::ipc::Fault;
use crate::ipc::MAX_RESPONSE;

pub(super) const MAX_LISTED_BYTES: usize = MAX_RESPONSE / 2;

pub(super) fn read_json<T: DeserializeOwned>(
    row: &Row<'_>,
    index: usize,
) -> rusqlite::Result<Option<T>> {
    let value: Option<String> = row.get(index)?;
    value
        .map(|value| {
            serde_json::from_str(&value).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(index, Type::Text, Box::new(error))
            })
        })
        .transpose()
        .map(Option::flatten)
}

pub(super) fn bounded_rows<T: Serialize>(
    rows: impl Iterator<Item = rusqlite::Result<T>>,
) -> Result<Vec<T>, Fault> {
    let mut result = Vec::new();
    let mut bytes = 0;
    for row in rows {
        let value = row?;
        bytes += serde_json::to_vec(&value)?.len() + 1;
        if bytes > MAX_LISTED_BYTES {
            return Err(Fault::new(
                "result_too_large",
                "state exceeds snapshot/list size limit; pagination is not yet supported",
            ));
        }
        result.push(value);
    }
    Ok(result)
}

pub(super) fn timestamp() -> Result<i64, Fault> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_secs()).unwrap_or(i64::MAX))
        .map_err(|error| Fault::new("clock_error", error.to_string()))
}
