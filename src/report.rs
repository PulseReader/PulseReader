use std::process::Command;

use pulse_design::Feedback;

pub const REPOSITORY: &str = "PulseReader/PulseReader";

const LONGEST_LINK: usize = 7_500;
const PASTE: &str = "The description is on your clipboard. Paste it here.";

pub struct Issue {
    pub link: String,
    pub copy: Option<String>,
}

pub fn issue(feedback: &Feedback, system: &str) -> Issue {
    let mut body = feedback.body.trim().to_string();
    if feedback.include_details {
        if !body.is_empty() {
            body.push_str("\n\n");
        }
        body.push_str(system);
    }
    let link = |body: &str| {
        format!(
            "https://github.com/{REPOSITORY}/issues/new?labels={}&title={}&body={}",
            feedback.kind.label(),
            encoded(&feedback.title),
            encoded(body),
        )
    };
    let whole = link(&body);
    if whole.len() <= LONGEST_LINK {
        return Issue {
            link: whole,
            copy: None,
        };
    }
    Issue {
        link: link(PASTE),
        copy: Some(body),
    }
}

pub fn system() -> String {
    let release = cfg!(target_os = "macos")
        .then(|| Command::new("sw_vers").arg("-productVersion").output().ok())
        .flatten()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|release| format!(" {}", release.trim()))
        .unwrap_or_default();
    let name = match std::env::consts::OS {
        "macos" => "macOS",
        "linux" => "Linux",
        other => other,
    };
    format!(
        "PulseReader {} on {name}{release} ({})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::ARCH
    )
}

fn encoded(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use pulse_design::FeedbackKind;

    use super::*;

    fn feedback(body: &str, include_details: bool) -> Feedback {
        Feedback {
            kind: FeedbackKind::Support,
            title: "Jump & hosts?".into(),
            body: body.to_string().into(),
            include_details,
        }
    }

    #[test]
    fn what_was_typed_arrives_in_the_link() {
        let made = issue(&feedback("one\ntwo é", true), "PulseReader 1");
        assert!(made.copy.is_none());
        assert_eq!(
            made.link,
            format!(
                "https://github.com/{REPOSITORY}/issues/new?labels=support\
                 &title=Jump%20%26%20hosts%3F\
                 &body=one%0Atwo%20%C3%A9%0A%0APulseReader%201"
            )
        );
    }

    #[test]
    fn details_are_left_out_when_asked() {
        let made = issue(&feedback("", false), "PulseReader 1");
        assert!(made.link.ends_with("&body="));
    }

    #[test]
    fn a_long_description_is_copied_instead() {
        let long = "word ".repeat(3_000);
        let made = issue(&feedback(&long, false), "PulseReader 1");
        assert!(made.link.len() <= LONGEST_LINK);
        assert_eq!(made.copy.as_deref(), Some(long.trim()));
    }
}
