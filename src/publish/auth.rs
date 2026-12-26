//! Publisher challenge/response as used by OBS librtmp. Only the challenge
//! response is appended to connect parameters. Never log these parameters.
use crate::{Code, Options};
use base64::{engine::general_purpose::STANDARD, Engine};
use md5::{Digest, Md5};
use std::collections::HashMap;

const FAILED: Code = "AUTH_FAILED";

pub(super) fn next(
    o: &Options,
    app: &str,
    previous: &str,
    description: &str,
) -> Result<String, Code> {
    let Some((_, mode)) = description.split_once("authmod=") else {
        return Err(if previous.is_empty() {
            "RTMP_CONNECT_FAILED"
        } else {
            FAILED
        });
    };
    let mode = mode
        .split([' ', ']', ';', '?', '&', ','])
        .next()
        .unwrap_or("");
    if !matches!(mode, "adobe" | "llnw") || app.contains("authmod=") {
        return Err(FAILED);
    }
    let user = o
        .username
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or(FAILED)?;
    let password = o
        .password
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or(FAILED)?;
    if user.contains(['?', '&', '#']) || user.chars().any(char::is_control) {
        return Err(FAILED);
    }
    let sep = if app.contains('?') { '&' } else { '?' };
    let login = format!("{sep}authmod={mode}&user={user}");
    if previous.is_empty() && description.contains("code=403 need auth") {
        return Ok(login);
    }
    // A repeated request for credentials, a changed auth mode or a replay
    // after the response ends this exchange.
    if previous != login {
        return Err(FAILED);
    }
    let (_, query) = description.split_once("?reason=needauth&").ok_or(FAILED)?;
    if query.len() > 4096 || query.contains(['#', '?']) || query.chars().any(char::is_control) {
        return Err(FAILED);
    }
    // Parse literal values. Base64 challenges may include '+' and '='.
    let mut params = HashMap::new();
    for field in query.split('&').filter(|f| !f.is_empty()) {
        let (name, value) = field.split_once('=').ok_or(FAILED)?;
        if params.insert(name, value).is_some() {
            return Err(FAILED);
        }
    }
    if params.get("user").copied() != Some(user) {
        return Err(FAILED);
    }
    let response = response(mode, user, password, app, &params, rand::random())?;
    Ok(login + &response)
}

// MD5 is mandated by these two legacy RTMP authentication protocols.
fn digest(fields: &[&str]) -> [u8; 16] {
    let mut md5 = Md5::new();
    for field in fields {
        md5.update(field.as_bytes());
    }
    md5.finalize().into()
}

fn response(
    mode: &str,
    user: &str,
    password: &str,
    app: &str,
    params: &HashMap<&str, &str>,
    random: [u8; 4],
) -> Result<String, Code> {
    let field = |name| params.get(name).copied().filter(|s| !s.is_empty());
    match mode {
        "adobe" => {
            let salt = field("salt").ok_or(FAILED)?;
            let opaque = field("opaque");
            let server = opaque.or_else(|| field("challenge")).ok_or(FAILED)?;
            let challenge = STANDARD.encode(random);
            let hash = STANDARD.encode(digest(&[user, salt, password]));
            let answer = STANDARD.encode(digest(&[&hash, server, &challenge]));
            Ok(format!(
                "&challenge={challenge}&response={answer}&opaque={}",
                opaque.unwrap_or_default()
            ))
        }
        "llnw" => {
            let nonce = field("nonce").ok_or(FAILED)?;
            let cnonce = hex::encode(random);
            let app = app.split('?').next().unwrap_or_default();
            let instance = if app.contains('/') { "" } else { "/_definst_" };
            let a1 = hex::encode(digest(&[user, ":live:", password]));
            let a2 = hex::encode(digest(&["publish:/", app, instance]));
            let answer = hex::encode(digest(&[
                &a1,
                ":",
                nonce,
                ":00000001:",
                &cnonce,
                ":auth:",
                &a2,
            ]));
            Ok(format!(
                "&nonce={nonce}&cnonce={cnonce}&nc=00000001&response={answer}"
            ))
        }
        _ => Err(FAILED),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adobe_prefers_opaque_and_preserves_base64() {
        let mut fields = HashMap::from([("salt", "s+=="), ("challenge", "abc+==")]);
        let answer = |fields: &HashMap<&str, &str>| {
            response("adobe", "alice", "demo", "live", fields, [1, 2, 3, 4]).unwrap()
        };
        assert_eq!(
            answer(&fields),
            "&challenge=AQIDBA==&response=rgFG/fQohYmZ4cej7tZcTA==&opaque="
        );
        fields.insert("opaque", "test-opaque");
        assert_eq!(
            answer(&fields),
            "&challenge=AQIDBA==&response=Ih8nNQzdBrDz02YsfGyR7w==&opaque=test-opaque"
        );
    }

    #[test]
    fn llnw_uses_instance_and_excludes_query() {
        let fields = HashMap::from([("nonce", "salt+==")]);
        for (app, expected) in [
            ("live?token=X", "7952ecd9ba53482d528a609af577f710"),
            ("live/one", "3ff767f96a4b2f156f393e46aee39fca"),
        ] {
            let answer = response("llnw", "alice", "demo", app, &fields, [1, 2, 3, 4]).unwrap();
            assert_eq!(
                answer,
                format!("&nonce=salt+==&cnonce=01020304&nc=00000001&response={expected}")
            );
        }
    }

    #[test]
    fn strict_authentication_sequence() {
        let ask = "[ code=403 need auth; authmod=adobe ]";
        let challenge = "[ authmod=adobe ] : ?reason=needauth&user=alice&salt=s+==&challenge=c";
        let mut o = Options::default();
        assert_eq!(next(&o, "live", "", "rejected"), Err("RTMP_CONNECT_FAILED"));
        assert_eq!(next(&o, "live", "", ask), Err(FAILED));
        o.username = Some("alice".into());
        o.password = Some("demo".into());
        let app = "live?token=X";
        let login = next(&o, app, "", ask).unwrap();
        assert_eq!(login, "&authmod=adobe&user=alice");
        let token = next(&o, app, &login, challenge).unwrap();
        assert!(token.starts_with("&authmod=adobe&user=alice&challenge="));
        assert!(token.ends_with("&opaque="));
        assert_eq!(next(&o, app, &token, challenge), Err(FAILED));
        assert_eq!(next(&o, app, &login, ask), Err(FAILED));
        assert_eq!(
            next(&o, app, &login, &challenge.replace("alice", "bob")),
            Err(FAILED)
        );
        assert_eq!(
            next(&o, app, &login, &challenge.replace("adobe", "llnw")),
            Err(FAILED)
        );
        assert_eq!(
            next(&o, app, &login, &challenge.replace("salt=", "other=")),
            Err(FAILED)
        );
    }
}
