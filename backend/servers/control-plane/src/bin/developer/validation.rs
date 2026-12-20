//! Shared checks on public identities in approval previews and receipts.
pub(super) fn digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|v| {
        v.len() == 64
            && v.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

pub(super) fn valid_bot(login: &str, user_id: &str) -> bool {
    login.strip_suffix("[bot]").is_some_and(|slug| {
        !slug.is_empty()
            && slug.len() <= 100
            && slug
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    }) && user_id
        .parse::<u64>()
        .is_ok_and(|id| id > 0 && id.to_string() == user_id)
}
