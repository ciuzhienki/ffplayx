//! Offers the desktop player for the types of file that it opens, in Open with and in Default apps of Windows, for the user alone, as `ffplayx --register` does where no installer did, such as for Scoop or the bare executable; `ffplayx --unregister` undoes it. The MSI of `ffplayx-packaging` writes the same keys for every user. Neither takes a default from another app, as Windows wants.

use crate::media_types;

const NAME: &str = "FFplayx";
const PROG_ID: &str = "FFplayx.File";
const CAPABILITIES: &str = r"Software\ciuzhienki\FFplayx\Capabilities";
const ROOT: &str = r"HKEY_CURRENT_USER\Software";

/// The `<summary>` of the AppStream file, which the MSI of `ffplayx-packaging` writes as the description of the player in Default apps too, as XML reads it: each run of white space as one space, and its entities as the characters they stand for.
fn summary() -> String {
    let xml = include_str!("../../packaging/org.ciuzhienki.ffplayx.metainfo.xml");
    let text = xml
        .split_once("<summary>")
        .and_then(|(_, rest)| rest.split_once("</summary>"))
        .map_or("", |(summary, _)| summary);
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// A string of a `.reg` file, in quotes, whose backslashes and quotes are escaped.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', r"\\").replace('"', "\\\""))
}

/// A key of the user, after `text`, with its values, each `"name"=data`, or `@=data` for an empty name.
fn key(text: &mut String, name: &str, values: &[(&str, String)]) {
    text.push_str(&format!("\n[{ROOT}\\{name}]\n"));
    for (value, data) in values {
        let value = if value.is_empty() {
            "@".to_string()
        } else {
            quoted(value)
        };
        text.push_str(&format!("{value}={data}\n"));
    }
}

/// The `.reg` file that adds the keys, with `exe` as the player that opens each file, or that deletes them.
fn registry(exe: &str, add: bool) -> String {
    let mut text = String::from("Windows Registry Editor Version 5.00\n");
    let extensions: Vec<String> = media_types::extensions().map(|e| format!(".{e}")).collect();
    if add {
        let open = quoted(&format!("\"{exe}\" -- \"%1\""));
        key(
            &mut text,
            &format!(r"Classes\{PROG_ID}"),
            &[("", quoted(NAME))],
        );
        key(
            &mut text,
            &format!(r"Classes\{PROG_ID}\DefaultIcon"),
            &[("", quoted(&format!("\"{exe}\",0")))],
        );
        key(
            &mut text,
            &format!(r"Classes\{PROG_ID}\shell\open\command"),
            &[("", open.clone())],
        );
        key(
            &mut text,
            r"Classes\Applications\ffplayx.exe",
            &[("FriendlyAppName", quoted(NAME))],
        );
        key(
            &mut text,
            r"Classes\Applications\ffplayx.exe\shell\open\command",
            &[("", open)],
        );
        let types: Vec<(&str, String)> = extensions
            .iter()
            .map(|e| (e.as_str(), quoted(PROG_ID)))
            .collect();
        key(
            &mut text,
            r"Classes\Applications\ffplayx.exe\SupportedTypes",
            &types,
        );
        key(
            &mut text,
            CAPABILITIES,
            &[
                ("ApplicationName", quoted(NAME)),
                ("ApplicationDescription", quoted(&summary())),
            ],
        );
        key(
            &mut text,
            &format!(r"{CAPABILITIES}\FileAssociations"),
            &types,
        );
        key(
            &mut text,
            "RegisteredApplications",
            &[(NAME, quoted(CAPABILITIES))],
        );
        for extension in &extensions {
            key(
                &mut text,
                &format!(r"Classes\{extension}\OpenWithProgids"),
                &[(PROG_ID, quoted(""))],
            );
        }
    } else {
        for name in [
            format!(r"Classes\{PROG_ID}"),
            r"Classes\Applications\ffplayx.exe".to_string(),
            r"ciuzhienki\FFplayx".to_string(),
        ] {
            text.push_str(&format!("\n[-{ROOT}\\{name}]\n"));
        }
        key(
            &mut text,
            "RegisteredApplications",
            &[(NAME, "-".to_string())],
        );
        for extension in &extensions {
            key(
                &mut text,
                &format!(r"Classes\{extension}\OpenWithProgids"),
                &[(PROG_ID, "-".to_string())],
            );
        }
    }
    text
}

/// Adds the keys, or deletes them, with `reg import` of Windows, for the executable that runs; says what it did.
pub fn apply(add: bool) -> Result<String, String> {
    if !cfg!(windows) {
        return Err(
            "only Windows takes --register; elsewhere, the desktop file of a package offers FFplayx"
                .into(),
        );
    }
    // Deleting a value makes its key first, so an undo of nothing would leave a key for every type.
    let registered = std::process::Command::new("reg")
        .args(["query", &format!(r"HKCU\Software\Classes\{PROG_ID}")])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if !add && !registered {
        return Ok("Open with and Default apps did not offer FFplayx".into());
    }
    let exe = std::env::current_exe().map_err(|err| format!("cannot find ffplayx.exe: {err}"))?;
    let text = registry(&exe.to_string_lossy(), add);
    let path = std::env::temp_dir().join(format!("ffplayx-{}.reg", std::process::id()));
    // `reg import` reads a file of UTF-16 with its byte order mark, as Registry Editor writes it.
    let bytes: Vec<u8> = std::iter::once(0xfeff_u16)
        .chain(text.replace('\n', "\r\n").encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    std::fs::write(&path, bytes)
        .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    let status = std::process::Command::new("reg")
        .arg("import")
        .arg(&path)
        .status();
    let _removed = std::fs::remove_file(&path);
    match status {
        Ok(status) if status.success() => Ok(if add {
            format!(
                "Open with and Default apps offer FFplayx for {} types of file",
                media_types::extensions().count()
            )
        } else {
            "Open with and Default apps no longer offer FFplayx".into()
        }),
        Ok(status) => Err(format!("reg import ended with {status}")),
        Err(err) => Err(format!("cannot run reg import: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r#"C:\Users\a "b"\scoop\apps\ffplayx\current\ffplayx.exe"#;

    #[test]
    fn registering_opens_each_type_with_the_running_player_after_its_options() {
        let text = registry(EXE, true);
        assert!(text.starts_with("Windows Registry Editor Version 5.00\n\n["));
        assert!(text.contains(
            "[HKEY_CURRENT_USER\\Software\\Classes\\FFplayx.File\\shell\\open\\command]\n@=\"\\\"C:\\\\Users\\\\a \\\"b\\\"\\\\scoop\\\\apps\\\\ffplayx\\\\current\\\\ffplayx.exe\\\" -- \\\"%1\\\"\"\n"
        ));
        for extension in ["mp3", "mkv", "avi", "m3u8", "srt"] {
            assert!(text.contains(&format!(
                "[HKEY_CURRENT_USER\\Software\\Classes\\.{extension}\\OpenWithProgids]\n\"FFplayx.File\"=\"\"\n"
            )));
            assert!(text.contains(&format!("\".{extension}\"=\"FFplayx.File\"\n")));
        }
        assert!(text.contains(
            "[HKEY_CURRENT_USER\\Software\\RegisteredApplications]\n\"FFplayx\"=\"Software\\\\ciuzhienki\\\\FFplayx\\\\Capabilities\"\n"
        ));
        assert!(!text.contains("[-"));
    }

    #[test]
    fn registering_describes_the_player_by_the_summary_of_its_appstream_file() {
        assert_eq!(summary(), "Media player with live spectrograms");
        assert!(registry(EXE, true).contains(
            "\"ApplicationName\"=\"FFplayx\"\n\"ApplicationDescription\"=\"Media player with live spectrograms\"\n"
        ));
    }

    #[test]
    fn unregistering_deletes_what_registering_adds_and_no_more() {
        let text = registry(EXE, false);
        assert!(text.contains("[-HKEY_CURRENT_USER\\Software\\Classes\\FFplayx.File]\n"));
        assert!(text.contains("[-HKEY_CURRENT_USER\\Software\\ciuzhienki\\FFplayx]\n"));
        assert!(text.contains(
            "[HKEY_CURRENT_USER\\Software\\Classes\\.mp3\\OpenWithProgids]\n\"FFplayx.File\"=-\n"
        ));
        assert!(text.contains("\"FFplayx\"=-\n"));
        assert!(!text.contains("[-HKEY_CURRENT_USER\\Software\\Classes\\.mp3"));
        assert!(!text.contains("ffplayx.exe\\\""));
    }
}
