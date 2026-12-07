//! What an element keeps of its keys or its commands in an attribute: a
//! line a record, its fields a tab apart (`keys`, `commands`).

/// `records` as an attribute keeps them: each record's fields a tab apart,
/// a line a record.
pub(crate) fn written(records: impl IntoIterator<Item = Vec<String>>) -> String {
    (records.into_iter())
        .map(|fields| fields.join("\t"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The fields of each record `attribute` holds, in their order.
pub(crate) fn read(attribute: &str) -> impl Iterator<Item = std::str::Split<'_, char>> + '_ {
    attribute.lines().map(|line| line.split('\t'))
}
