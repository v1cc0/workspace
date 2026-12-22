use serde::{Deserialize, Serialize};

pub const RESPOND_PATH: &str = "/v1/assistant/respond";
pub const IMAGE_PATH: &str = "/v1/assistant/image";
pub const PROMPT_LIMIT: u32 = 12_000;
pub const PAGE_TEXT_LIMIT: usize = 12_000;
pub const CURRENT_NOTE_BYTES: usize = 64 * 1024;
pub const HISTORY_TURNS: usize = 12;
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

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Chat {
    pub tab: Tab,
    pub messages: Vec<Message>,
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
