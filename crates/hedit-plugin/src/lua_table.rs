//! Validate array shape independently of the consumer's value codec.
use crate::Error;
use mlua::{Table, Value};

pub(crate) fn dense_array_len(table: &Table, max: usize) -> Result<usize, Error> {
    let len = table.raw_len();
    if len > max {
        return Err(Error::ReturnSize);
    }
    let mut count = 0;
    for pair in table.clone().pairs::<Value, Value>() {
        let (key, _) = pair.map_err(|_| Error::Execution)?;
        let Value::Integer(key) = key else {
            return Err(Error::ReturnType);
        };
        if key < 1 || usize::try_from(key).map_or(true, |index| index > len) {
            return Err(Error::ReturnType);
        }
        count += 1;
        if count > max {
            return Err(Error::ReturnSize);
        }
    }
    if count != len {
        return Err(Error::ReturnType);
    }
    Ok(len)
}
