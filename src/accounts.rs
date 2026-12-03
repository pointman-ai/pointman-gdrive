//! Which Google accounts a call uses. Each is a label in the vault (`gdrive.work` is `work`). A call may name one with
//! `account`; else the `account` setting's is used. With neither, a call uses every account signed in.

use anyhow::bail;

use crate::CLIENT_ITEM;

/// The accounts' labels from the vault's `gdrive.*` names: sorted, without the OAuth client's.
pub fn labels(items: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = items
        .into_iter()
        .filter(|n| n != CLIENT_ITEM)
        .filter_map(|n| n.strip_prefix("gdrive.").map(String::from))
        .filter(|l| !l.is_empty())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The vault item of a label.
pub fn item(label: &str) -> String {
    format!("gdrive.{label}")
}

fn listed(have: &[String]) -> String {
    if have.is_empty() {
        "none".into()
    } else {
        have.join(", ")
    }
}

fn none_signed_in() -> anyhow::Error {
    anyhow::anyhow!(
        "no Google account is signed in: add the OAuth client with /gdrive client if it isn't there, then type \
         /gdrive add <label> in the app and tap Sign in"
    )
}

/// The one account the call or the setting names, if either does, and that it's signed in.
pub fn named(have: &[String], asked: &str, setting: &str) -> anyhow::Result<Option<String>> {
    let (want, from) = match (asked.trim(), setting.trim()) {
        ("", "") => return Ok(None),
        ("", s) => (s, "the account setting"),
        (a, _) => (a, "account"),
    };
    if have.iter().any(|h| h == want) {
        return Ok(Some(want.to_string()));
    }
    if have.is_empty() {
        return Err(none_signed_in());
    }
    bail!(
        "no Google account {want} is signed in ({from}); there's {}: pass account=<label> of one of them, or sign \
         {want} in with /gdrive add {want}",
        listed(have)
    )
}

/// The accounts a read uses: the one named, else every one signed in.
pub fn for_read(have: &[String], asked: &str, setting: &str) -> anyhow::Result<Vec<String>> {
    if let Some(one) = named(have, asked, setting)? {
        return Ok(vec![one]);
    }
    if have.is_empty() {
        return Err(none_signed_in());
    }
    Ok(have.to_vec())
}

/// The account a write that finds no file first (a new file) uses: the one named, else the only one signed in. With
/// several and none named, it stops and lists them, rather than guess.
pub fn for_write(have: &[String], asked: &str, setting: &str) -> anyhow::Result<String> {
    if let Some(one) = named(have, asked, setting)? {
        return Ok(one);
    }
    match have {
        [] => Err(none_signed_in()),
        [one] => Ok(one.clone()),
        _ => {
            bail!("{} Google accounts are signed in ({}): pass account=<label> to say which", have.len(), listed(have))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn have() -> Vec<String> {
        labels(vec!["gdrive.work".into(), "gdrive.client".into(), "gdrive.personal".into()])
    }

    #[test]
    fn the_client_isnt_an_account() {
        assert_eq!(have(), ["personal", "work"]);
        assert_eq!(item("work"), "gdrive.work");
    }

    #[test]
    fn a_read_uses_the_one_named_else_every_one() {
        assert_eq!(for_read(&have(), "", "").unwrap(), ["personal", "work"]);
        assert_eq!(for_read(&have(), "work", "").unwrap(), ["work"]);
        assert_eq!(for_read(&have(), "", "personal").unwrap(), ["personal"]);
        assert_eq!(for_read(&have(), "work", "personal").unwrap(), ["work"], "the call's beats the setting's");
        let e = for_read(&have(), "school", "").unwrap_err().to_string();
        assert!(e.contains("school") && e.contains("personal, work") && e.contains("/gdrive add school"), "{e}");
        let e = for_read(&have(), "", "school").unwrap_err().to_string();
        assert!(e.contains("the account setting"), "{e}");
    }

    #[test]
    fn a_write_uses_the_one_named_else_the_only_one() {
        assert_eq!(for_write(&have(), "work", "").unwrap(), "work");
        assert_eq!(for_write(&have(), "", "personal").unwrap(), "personal");
        assert_eq!(for_write(&["work".to_string()], "", "").unwrap(), "work");
        let e = for_write(&have(), "", "").unwrap_err().to_string();
        assert!(e.contains("2 Google accounts") && e.contains("personal, work") && e.contains("account="), "{e}");
    }

    #[test]
    fn with_none_signed_in_it_says_how() {
        for e in [
            for_read(&[], "", "").unwrap_err(),
            for_read(&[], "w", "").unwrap_err(),
            for_write(&[], "", "").unwrap_err(),
        ] {
            assert!(e.to_string().contains("/gdrive add"), "{e}");
        }
    }
}
