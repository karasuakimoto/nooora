use poise::serenity_prelude::{
    ButtonStyle, Colour, CreateActionRow, CreateAttachment, CreateButton, CreateEmbed,
    CreateEmbedFooter, CreateInteractionResponseMessage, EditAttachments, EditInteractionResponse,
};

use crate::error::EMBED_COLOR;
use crate::models::RarityTier;

pub const FOOTER_TEXT: &str = "Nooora • Fantasy Card Realm";

pub fn rarity_icon(tier: RarityTier) -> &'static str {
    match tier {
        RarityTier::Standard => "✦",
        RarityTier::Rare => "❖",
        RarityTier::Shiny => "★",
        RarityTier::ThreeD => "◈",
        RarityTier::Event => "♛",
    }
}

pub fn rarity_badge(tier: RarityTier) -> &'static str {
    match tier {
        RarityTier::Standard => "✦ Standard",
        RarityTier::Rare => "❖ Rare",
        RarityTier::Shiny => "★ Shiny",
        RarityTier::ThreeD => "◈ 3D",
        RarityTier::Event => "♛ Event",
    }
}

pub fn rarity_color_u32(tier: RarityTier) -> u32 {
    match tier {
        RarityTier::Standard => 0xC8CB_D6,
        RarityTier::Rare => 0x3B82_F6,
        RarityTier::Shiny => 0xF5B7_31,
        RarityTier::ThreeD => 0xA855_F7,
        RarityTier::Event => 0xF43F_5E,
    }
}

pub fn rarity_rank(tier: RarityTier) -> u8 {
    match tier {
        RarityTier::Standard => 1,
        RarityTier::Rare => 2,
        RarityTier::Shiny => 3,
        RarityTier::ThreeD => 4,
        RarityTier::Event => 5,
    }
}

pub fn progress_bar(have: i64, need: i64, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let filled = if need <= 0 {
        width
    } else {
        let clamped = have.clamp(0, need);
        ((clamped as i128 * width as i128) / need as i128).clamp(0, width as i128) as usize
    };
    format!(
        "{}{}",
        "▰".repeat(filled),
        "▱".repeat(width.saturating_sub(filled))
    )
}

pub fn format_gold(amount: i64) -> String {
    let negative = amount < 0;
    let digits = amount.unsigned_abs().to_string();
    let len = digits.len();
    let mut out = String::with_capacity(len + len / 3 + 1);
    if negative {
        out.push('-');
    }
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (len - idx) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn embed_colored(
    title: impl Into<String>,
    description: impl Into<String>,
    color: u32,
) -> CreateEmbed {
    CreateEmbed::new()
        .title(title)
        .description(description)
        .color(Colour::new(color))
        .footer(CreateEmbedFooter::new(FOOTER_TEXT))
}

pub fn embed(title: impl Into<String>, description: impl Into<String>) -> CreateEmbed {
    embed_colored(title, description, EMBED_COLOR)
}

pub fn button(id: impl Into<String>, label: impl Into<String>, style: ButtonStyle) -> CreateButton {
    CreateButton::new(id).label(label).style(style)
}

pub fn link_button(url: impl Into<String>, label: impl Into<String>) -> CreateButton {
    CreateButton::new_link(url).label(label)
}

pub fn row(buttons: Vec<CreateButton>) -> CreateActionRow {
    CreateActionRow::Buttons(buttons)
}

pub fn chunk_buttons(buttons: Vec<CreateButton>) -> Vec<CreateActionRow> {
    buttons
        .chunks(5)
        .map(|chunk| CreateActionRow::Buttons(chunk.to_vec()))
        .collect()
}

pub struct View {
    pub content: String,
    pub embed: CreateEmbed,
    pub components: Vec<CreateActionRow>,
    pub file: Option<(Vec<u8>, String)>,
}

impl View {
    pub fn new(embed: CreateEmbed) -> Self {
        Self {
            content: String::new(),
            embed,
            components: Vec::new(),
            file: None,
        }
    }

    pub fn content(mut self, content: impl Into<String>) -> Self {
        self.content = content.into();
        self
    }

    pub fn components(mut self, components: Vec<CreateActionRow>) -> Self {
        self.components = components;
        self
    }

    pub fn file(mut self, bytes: Vec<u8>, name: impl Into<String>) -> Self {
        self.file = Some((bytes, name.into()));
        self
    }

    pub fn into_reply(self) -> poise::CreateReply {
        let mut reply = poise::CreateReply::default()
            .content(self.content)
            .embed(self.embed)
            .components(self.components);
        if let Some((bytes, name)) = self.file {
            reply = reply.attachment(CreateAttachment::bytes(bytes, name));
        }
        reply
    }

    pub fn into_message(self) -> CreateInteractionResponseMessage {
        let mut message = CreateInteractionResponseMessage::new()
            .content(self.content)
            .embed(self.embed)
            .components(self.components);
        if let Some((bytes, name)) = self.file {
            message = message.add_file(CreateAttachment::bytes(bytes, name));
        }
        message
    }

    pub fn into_update(self) -> CreateInteractionResponseMessage {
        let mut message = CreateInteractionResponseMessage::new()
            .content(self.content)
            .embed(self.embed)
            .components(self.components);
        if let Some((bytes, name)) = self.file {
            message = message.files([CreateAttachment::bytes(bytes, name)]);
        } else {
            message = message.files(std::iter::empty());
        }
        message
    }

    pub fn into_edit(self) -> EditInteractionResponse {
        let mut edit = EditInteractionResponse::new()
            .content(self.content)
            .embed(self.embed)
            .components(self.components);
        if let Some((bytes, name)) = self.file {
            edit = edit.attachments(EditAttachments::new().add(CreateAttachment::bytes(bytes, name)));
        } else {
            edit = edit.attachments(EditAttachments::new());
        }
        edit
    }
}

pub fn trunc(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_gold_with_commas() {
        assert_eq!(format_gold(0), "0");
        assert_eq!(format_gold(999), "999");
        assert_eq!(format_gold(1_000), "1,000");
        assert_eq!(format_gold(1_250), "1,250");
        assert_eq!(format_gold(1_234_567), "1,234,567");
        assert_eq!(format_gold(-12_500), "-12,500");
    }

    #[test]
    fn builds_clamped_progress_bars() {
        assert_eq!(progress_bar(0, 10, 5), "▱▱▱▱▱");
        assert_eq!(progress_bar(5, 10, 6), "▰▰▰▱▱▱");
        assert_eq!(progress_bar(25, 10, 4), "▰▰▰▰");
        assert_eq!(progress_bar(-4, 10, 4), "▱▱▱▱");
        assert_eq!(progress_bar(3, 0, 4), "▰▰▰▰");
        assert_eq!(progress_bar(3, 10, 0), "");
    }

    #[test]
    fn rarity_helpers_are_ordered_and_distinct() {
        assert!(rarity_rank(RarityTier::Standard) < rarity_rank(RarityTier::Rare));
        assert!(rarity_rank(RarityTier::Rare) < rarity_rank(RarityTier::Shiny));
        assert!(rarity_rank(RarityTier::Shiny) < rarity_rank(RarityTier::ThreeD));
        assert!(rarity_rank(RarityTier::ThreeD) < rarity_rank(RarityTier::Event));
        assert_eq!(rarity_icon(RarityTier::Event), "♛");
        assert_eq!(rarity_badge(RarityTier::ThreeD), "◈ 3D");
        assert_eq!(rarity_color_u32(RarityTier::Shiny), 0xF5B7_31);
    }
}
