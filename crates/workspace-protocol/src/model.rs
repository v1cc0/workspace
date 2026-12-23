use serde::{Deserialize, Serialize};

pub const RESPOND_PATH: &str = "/v1/assistant/respond";
pub const IMAGE_PATH: &str = "/v1/assistant/image";
pub const PROMPT_LIMIT: u32 = 12_000;
pub const PAGE_TEXT_LIMIT: usize = 12_000;
pub const CURRENT_NOTE_BYTES: usize = 64 * 1024;
pub const HISTORY_PAIRS: usize = 4;
const HISTORY_MESSAGE_BYTES: usize = 1024;
const HISTORY_TOTAL_BYTES: usize = 6144;
pub const PDF_BYTES: usize = 20 * 1024 * 1024;
pub const IMAGE_JSON_BYTES: usize = 24 * 1024 * 1024;
pub const MODEL_BODY_BYTES: usize = 4 * PDF_BYTES.div_ceil(3) + 128 * 1024;

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    Notes,
    Browser,
}

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub role: Role,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub png: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Pdf {
    pub name: String,
    pub base64: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CurrentNote {
    pub title: String,
    pub markdown: String,
    pub truncated: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ConversationPair {
    pub user: String,
    pub assistant: String,
}

/// Keep the newest complete pairs in chronological order, within the UTF-8 byte limits.
pub fn bounded_history(mut history: Vec<ConversationPair>) -> Vec<ConversationPair> {
    let mut bytes = 0;
    let mut bounded = Vec::new();
    while let Some(mut pair) = history.pop() {
        for text in [&mut pair.user, &mut pair.assistant] {
            let trimmed = text.trim();
            *text = trimmed[..trimmed.floor_char_boundary(HISTORY_MESSAGE_BYTES)].to_owned();
        }
        if pair.user.is_empty() || pair.assistant.is_empty() {
            continue;
        }
        bytes += pair.user.len() + pair.assistant.len();
        if bytes > HISTORY_TOTAL_BYTES {
            break;
        }
        bounded.push(pair);
        if bounded.len() == HISTORY_PAIRS {
            break;
        }
    }
    bounded.reverse();
    bounded
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Chat {
    pub tab: Tab,
    pub messages: Vec<Message>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<ConversationPair>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pdf: Option<Pdf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_note: Option<CurrentNote>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Image {
    pub prompt: String,
    pub ratio: ImageRatio,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub png: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageRatio {
    LandscapeFourThree,
    LandscapeSixteenNine,
    LandscapeSixteenTen,
    PortraitThreeFour,
    PortraitNineSixteen,
    PortraitTenSixteen,
}

impl ImageRatio {
    pub const ALL: [Self; 6] = [
        Self::LandscapeFourThree,
        Self::LandscapeSixteenNine,
        Self::LandscapeSixteenTen,
        Self::PortraitThreeFour,
        Self::PortraitNineSixteen,
        Self::PortraitTenSixteen,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::LandscapeFourThree => "4:3",
            Self::LandscapeSixteenNine => "16:9",
            Self::LandscapeSixteenTen => "16:10",
            Self::PortraitThreeFour => "3:4",
            Self::PortraitNineSixteen => "9:16",
            Self::PortraitTenSixteen => "10:16",
        }
    }

    pub fn size(self) -> &'static str {
        match self {
            Self::LandscapeFourThree => "1024x768",
            Self::LandscapeSixteenNine => "1536x864",
            Self::LandscapeSixteenTen => "1536x960",
            Self::PortraitThreeFour => "768x1024",
            Self::PortraitNineSixteen => "864x1536",
            Self::PortraitTenSixteen => "960x1536",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn history_wire_defaults_empty_and_round_trips_pairs() {
        let old = json!({"tab":"notes", "messages":[{"role":"user","text":"C","png":"image"}]});
        let mut request: Chat = serde_json::from_value(old.clone()).unwrap();
        assert!(request.history.is_empty());
        assert_eq!(serde_json::to_value(&request).unwrap(), old);
        request.history = vec![ConversationPair {
            user: "Choices?".into(),
            assistant: "A, B, C".into(),
        }];
        let with_history = serde_json::to_value(&request).unwrap();
        assert_eq!(with_history["messages"], old["messages"]);
        let decoded: Chat = serde_json::from_value(with_history).unwrap();
        assert_eq!(decoded.history, request.history);
    }

    #[test]
    fn bounded_history_keeps_a_utf8_complete_newest_suffix() {
        let input = (0..5)
            .map(|index| ConversationPair {
                user: format!("{index}{}", "🙂".repeat(400)),
                assistant: "界".repeat(400),
            })
            .collect();
        let history = bounded_history(input);
        assert_eq!(history.len(), 3);
        for (index, pair) in (2..5).zip(history) {
            assert_eq!(pair.user, format!("{index}{}", "🙂".repeat(255)));
            assert_eq!(pair.assistant, "界".repeat(341));
        }
        let small = (0..5)
            .map(|n| ConversationPair {
                user: format!("{}{n}", " ".repeat(1100)),
                assistant: "ok".into(),
            })
            .collect();
        let history = bounded_history(small);
        assert_eq!(
            history
                .iter()
                .map(|pair| pair.user.as_str())
                .collect::<Vec<_>>(),
            ["1", "2", "3", "4"]
        );
    }
}
