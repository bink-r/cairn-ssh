//! Error texts for the user.

use std::error::Error;

/// The error and everything that caused it.
pub fn describe(error: &dyn Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(cause.to_string().trim_end());
        source = cause.source();
    }
    text
}

/// [`describe`], starting with a capital letter. There is no full stop at the
/// end.
pub fn sentence(error: &dyn Error) -> String {
    let text = describe(error);
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => text,
    }
}
