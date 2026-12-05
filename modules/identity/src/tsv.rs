//! DOMjudge roster TSV fields and account entries.
use std::borrow::Cow;

use crate::{AccountInput, IdentityError, Role};

pub fn escape_field(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

pub fn unescape_field(value: &str) -> Cow<'_, str> {
    if !value.contains('\\') {
        return Cow::Borrowed(value);
    }
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            other => {
                out.push('\\');
                out.extend(other);
            }
        }
    }
    Cow::Owned(out)
}

pub struct AccountRow {
    pub account: AccountInput,
    pub team_name: Option<String>,
}

/// Stock team logins embed one numeric run, with optional leading zeroes.
pub fn numeric_alias(value: &str) -> Option<&str> {
    let start = value.find(|ch: char| ch.is_ascii_digit())?;
    let tail = &value[start..];
    let width = tail.bytes().take_while(u8::is_ascii_digit).count();
    if tail[width..].bytes().any(|ch| ch.is_ascii_digit()) {
        return None;
    }
    normalize_digits(&tail[..width])
}

pub fn normalize_digits(value: &str) -> Option<&str> {
    if value.is_empty() || !value.bytes().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let bare = value.trim_start_matches('0');
    Some(if bare.is_empty() { "0" } else { bare })
}

pub fn parse_accounts(body: &str) -> Result<Vec<AccountRow>, IdentityError> {
    const INVALID: IdentityError = IdentityError::Invalid("invalid_accounts_tsv");
    let mut lines = body.trim_start_matches('\u{feff}').lines();
    let (header, version) = lines
        .next()
        .and_then(|line| line.trim_end().split_once('\t'))
        .ok_or(INVALID)?;
    if version != "1"
        || !["File_Version", "accounts"]
            .into_iter()
            .any(|value| value.eq_ignore_ascii_case(header))
    {
        return Err(INVALID);
    }

    lines
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let row = line.split('\t').map(unescape_field).collect::<Vec<_>>();
            if !(4..=5).contains(&row.len()) || row[2].is_empty() {
                return Err(INVALID);
            }
            let role = match row[0].as_ref() {
                "team" => Role::Team,
                "judge" | "jury" => Role::Jury,
                "admin" => Role::Admin,
                "balloon" => Role::Balloon,
                _ => return Err(INVALID),
            };
            Ok(AccountRow {
                team_name: (role == Role::Team).then(|| row[1].to_string()),
                account: AccountInput {
                    username: row[2].to_string(),
                    password: (!row[3].is_empty()).then(|| row[3].to_string()),
                    roles: vec![role],
                    ip_allowlist: row
                        .get(4)
                        .filter(|ip| !ip.is_empty())
                        .map(|ip| vec![ip.to_string()])
                        .unwrap_or_default(),
                },
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_variants_preserve_native_fields() {
        for header in ["fIlE_vErSiOn", "AcCoUnTs"] {
            let text = format!("\u{feff}{header}\t1\r\nteam\t一队\\t甲\\r\\n\\\\乙\tteam-007\tpass\\t\\\\\\nword\t\r\n");
            let rows = parse_accounts(&text).unwrap();
            assert_eq!(rows[0].team_name.as_deref(), Some("一队\t甲\r\n\\乙"));
            assert_eq!(rows[0].account.password.as_deref(), Some("pass\t\\\nword"));
            assert_eq!(numeric_alias(&rows[0].account.username), Some("7"));
        }
        assert_eq!(numeric_alias("Team000A"), Some("0"));
        assert_eq!(numeric_alias("Team7A8"), None);
        assert_eq!(numeric_alias("Team"), None);
        let raw = "字面\\t\t换行\r\n末尾\\";
        assert_eq!(unescape_field(&escape_field(raw)), raw);
    }
}
