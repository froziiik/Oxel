//! The interface is written for a Mac. On other systems the same words name what is there: `mac!("Show in Finder")`
//! is "Show in Files" on Linux and "Show in File Explorer" on Windows.

/// `text` for the system that Oxel runs on.
pub fn here(text: String) -> String {
    if cfg!(target_os = "macos") { text } else { elsewhere(&text, cfg!(windows)) }
}

/// Text that stands in the code. It's changed once and then stays.
#[macro_export]
macro_rules! mac {
    ($text:literal) => {{
        static TEXT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| $crate::words::here($text.into()));
        TEXT.as_str()
    }};
}

fn elsewhere(text: &str, windows: bool) -> String {
    let (files, trash, secrets, system) = match windows {
        true => ("File Explorer", "the Recycle Bin", "Credential Manager", "Windows"),
        false => ("Files", "the trash", "keyring", "the system"),
    };
    // Longer ones first, because some have others in them.
    let words = [
        ("this Mac", "this computer"),
        ("This Mac", "This computer"),
        ("your Mac", "your computer"),
        ("a Mac", "macOS"),
        ("the Finder", files),
        ("Finder", files),
        ("the Trash", trash),
        ("Keychain", secrets),
        ("macOS notifications", "notifications"),
        ("macOS", system),
    ];
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    'next: while let Some(c) = rest.chars().next() {
        for (word, other) in words {
            if let Some(after) = rest.strip_prefix(word) {
                out.push_str(other);
                rest = after;
                continue 'next;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_system_has_its_words() {
        assert_eq!(elsewhere("Show in Finder", true), "Show in File Explorer");
        assert_eq!(elsewhere("Move 3 files to the Trash", false), "Move 3 files to the trash");
        assert_eq!(elsewhere("Clone to this Mac…", false), "Clone to this computer…");
        assert_eq!(elsewhere("Set it up under This Mac first", true), "Set it up under This computer first");
        assert_eq!(elsewhere("Match macOS or pick light or dark.", true), "Match Windows or pick light or dark.");
        assert_eq!(elsewhere("Show macOS notifications.", false), "Show notifications.");
        // Nothing is changed twice.
        assert_eq!(elsewhere("only on a Mac so far", true), "only on macOS so far");
        assert_eq!(mac!("Clone to this Mac…"), here("Clone to this Mac…".into()));
    }
}
