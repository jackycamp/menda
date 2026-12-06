//! Shared row helpers, size limits, timestamps.

use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Row;
use rusqlite::types::Type;
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::Error;

pub(crate) const MAX_LISTED_BYTES: usize = 512 * 1024;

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
) -> Result<Vec<T>, Error> {
    let mut result = Vec::new();
    let mut bytes = 0;
    for row in rows {
        let value = row?;
        bytes += serde_json::to_vec(&value)?.len() + 1;
        if bytes > MAX_LISTED_BYTES {
            return Err(Error::ResultTooLarge);
        }
        result.push(value);
    }
    Ok(result)
}

pub(crate) fn timestamp() -> Result<i64, Error> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_secs()).unwrap_or(i64::MAX))?)
}
