//! Decode stored JSON columns and keep listed rows within one response.

use rusqlite::Row;
use rusqlite::types::Type;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::ipc::Fault;
use crate::ipc::protocol::MAX_RESPONSE;

pub(crate) fn read_json<T: DeserializeOwned>(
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

pub(crate) fn bounded_rows<T: Serialize>(
    rows: impl Iterator<Item = rusqlite::Result<T>>,
) -> Result<Vec<T>, Fault> {
    let mut result = Vec::new();
    let mut bytes = 0;
    for row in rows {
        let value = row?;
        bytes += serde_json::to_vec(&value)?.len() + 1;
        if bytes > MAX_RESPONSE / 2 {
            return Err(Fault::new(
                "result_too_large",
                "state exceeds snapshot/list size limit; pagination is not yet supported",
            ));
        }
        result.push(value);
    }
    Ok(result)
}
