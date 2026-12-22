use poise::serenity_prelude::{
    ButtonStyle, CreateActionRow, CreateAttachment, CreateEmbed, CreateMessage,
};

use crate::db::drops;
use crate::engine::renderer::{CardFace, RenderedAsset};
use crate::error::{BotError, EMBED_COLOR};
use crate::ids::snowflake_i64;
use crate::images;
use crate::models::{discord_rel, CardVariant, Cosmetics, RarityTier};
use crate::state::{AppState, Context};
use crate::ui::{self, button, row};

/// Spend a drop charge and post three cards to grab.
#[poise::command(prefix_command, slash_command, rename = "drop", aliases("d"))]
pub async fn drop(ctx: Context<'_>) -> Result<(), BotError> {
    issue(ctx).await
}

/// Show drop and grab charges with live timestamps.
#[poise::command(prefix_command, slash_command, rename = "cooldown", aliases("cd"))]
pub async fn cooldown(ctx: Context<'_>) -> Result<(), BotError> {
    let embed = crate::commands::hub::profile_embed(ctx).await?;
    ctx.send(poise::CreateReply::default().embed(embed)).await?;
    Ok(())
}

struct DropPost {
    drop_id: i64,
    user_id: i64,
    content: String,
    asset: RenderedAsset,
    embed: CreateEmbed,
    components: Vec<CreateActionRow>,
}

async fn build_drop(
    state: &AppState,
    user_id: i64,
    channel_id: i64,
    guild_id: Option<i64>,
) -> Result<DropPost, BotError> {
    let opened = drops::open_drop(&state.db, user_id, channel_id, guild_id, &state.config).await?;
    let faces = faces_for_templates(state, &opened).await;
    let fonts = state.fonts.clone();
    let rendered = tokio::task::spawn_blocking(move || {
        crate::engine::renderer::render_drop_strip(&fonts, &faces)
    })
    .await
    .map_err(|err| BotError::user_message(format!("renderer task failed: {err}")));
    let asset = match rendered {
        Ok(Ok(asset)) => asset,
        Ok(Err(err)) | Err(err) => {
            drops::refund_unclaimed(&state.db, opened.drop_id, user_id, state.config.drop_max)
                .await?;
            return Err(err);
        }
    };
    let slots = drops::load_slots(&state.db, opened.drop_id).await?;
    let content = drop_hype_banner(&slots);
    let embed = drop_embed(&opened, &slots, asset.filename);
    let components = grab_rows(opened.drop_id, &slots);
    Ok(DropPost {
        drop_id: opened.drop_id,
        user_id,
        content,
        asset,
        embed,
        components,
    })
}

pub async fn issue(ctx: Context<'_>) -> Result<(), BotError> {
    ctx.defer().await?;
    let state = ctx.data().clone();
    let user_id = snowflake_i64(ctx.author().id.get())?;
    let channel_id = snowflake_i64(ctx.channel_id().get())?;
    let guild_id = ctx
        .guild_id()
        .map(|id| snowflake_i64(id.get()))
        .transpose()?;
    let post = build_drop(&state, user_id, channel_id, guild_id).await?;
    let message = match ctx
        .send(
            poise::CreateReply::default()
                .content(post.content)
                .embed(post.embed)
                .attachment(CreateAttachment::bytes(
                    post.asset.bytes,
                    post.asset.filename,
                ))
                .components(post.components),
        )
        .await
    {
        Ok(handle) => handle,
        Err(err) => {
            drops::refund_unclaimed(&state.db, post.drop_id, post.user_id, state.config.drop_max)
                .await?;
            return Err(BotError::Discord(err));
        }
    };
    if let Ok(sent) = message.message().await {
        drops::attach_message(&state.db, post.drop_id, snowflake_i64(sent.id.get())?).await?;
    }
    Ok(())
}

pub async fn post_to_channel(
    state: &AppState,
    http: &poise::serenity_prelude::Http,
    channel_id: poise::serenity_prelude::ChannelId,
    guild_id: Option<i64>,
    user_id: i64,
) -> Result<(), BotError> {
    let post = build_drop(state, user_id, snowflake_i64(channel_id.get())?, guild_id).await?;
    let message = channel_id
        .send_message(
            http,
            CreateMessage::new()
                .content(post.content)
                .embed(post.embed)
                .add_file(CreateAttachment::bytes(
                    post.asset.bytes,
                    post.asset.filename,
                ))
                .components(post.components),
        )
        .await;
    match message {
        Ok(sent) => {
            drops::attach_message(&state.db, post.drop_id, snowflake_i64(sent.id.get())?).await?;
            Ok(())
        }
        Err(err) => {
            drops::refund_unclaimed(&state.db, post.drop_id, post.user_id, state.config.drop_max)
                .await?;
            Err(BotError::Discord(err))
        }
    }
}

pub async fn faces_for_templates(state: &AppState, opened: &drops::OpenDrop) -> [CardFace; 3] {
    let (img0, img1, img2) = tokio::join!(
        images::load_base(
            state,
            opened
                .templates
                .first()
                .and_then(|t| t.base_image_url.as_deref())
        ),
        images::load_base(
            state,
            opened
                .templates
                .get(1)
                .and_then(|t| t.base_image_url.as_deref())
        ),
        images::load_base(
            state,
            opened
                .templates
                .get(2)
                .and_then(|t| t.base_image_url.as_deref())
        ),
    );
    let mut loaded = [img0, img1, img2].into_iter();
    let mut faces = Vec::new();
    for (index, template) in opened.templates.iter().enumerate() {
        let variant = CardVariant::from_rarity(RarityTier::parse(&template.rarity_tier))
            .db()
            .to_string();
        faces.push(CardFace {
            character_name: template.character_name.clone(),
            series_name: template.series_name.clone(),
            series_id: template.series_id.clone(),
            rarity: template.rarity_tier.clone(),
            variant,
            print_number: None,
            card_uid: None,
            base_png: loaded.next().flatten(),
            cosmetics: Cosmetics::default(),
            slot_label: Some((index as u8) + 1),
            claimed: false,
        });
    }
    faces.try_into().unwrap_or_else(|_| {
        panic!("drop always rolls 3 templates");
    })
}

pub fn highest_unclaimed_rarity(slots: &[drops::SlotView]) -> Option<RarityTier> {
    slots
        .iter()
        .filter(|slot| slot.claimed_by.is_none())
        .map(|slot| RarityTier::parse(&slot.rarity_tier))
        .max_by_key(|tier| ui::rarity_rank(*tier))
}

pub fn drop_hype_banner(slots: &[drops::SlotView]) -> String {
    match highest_unclaimed_rarity(slots) {
        Some(RarityTier::Event) => {
            "♛ **MYTHIC EVENT DROP!** An **Event** card has materialized — claim it before the rift closes!".to_string()
        }
        Some(RarityTier::ThreeD) => {
            "◈ **DIMENSIONAL 3D DROP!** A prismatic **3D** card is shimmering on the altar!".to_string()
        }
        Some(RarityTier::Shiny) => {
            "★ **SHINY DROP!** A golden **Shiny** card is gleaming in this draw!".to_string()
        }
        _ => String::new(),
    }
}

pub fn drop_embed(
    opened: &drops::OpenDrop,
    slots: &[drops::SlotView],
    filename: &str,
) -> CreateEmbed {
    let highest = highest_unclaimed_rarity(slots);
    let color = highest.map(ui::rarity_color_u32).unwrap_or(EMBED_COLOR);
    let title = match highest {
        None => "✦ Arcane Card Drop • Complete".to_string(),
        Some(tier) if ui::rarity_rank(tier) >= ui::rarity_rank(RarityTier::Shiny) => {
            format!("{} Jackpot Card Drop!", ui::rarity_icon(tier))
        }
        Some(_) => "✦ Arcane Card Drop".to_string(),
    };

    let lines: Vec<String> = slots
        .iter()
        .map(|slot| {
            let tier = RarityTier::parse(&slot.rarity_tier);
            let badge = ui::rarity_badge(tier);
            let state = match (slot.claimed_by, slot.print_number) {
                (Some(uid), Some(print)) => format!("✓ Claimed by <@{uid}> (`#{print}`)"),
                (Some(uid), None) => format!("✓ Claimed by <@{uid}>"),
                (None, _) => "🟢 Open".to_string(),
            };
            format!(
                "**{}.** `[{}]` **{}** — *{}* (`{}`) • {state}",
                slot.slot, badge, slot.character_name, slot.series_name, slot.series_id
            )
        })
        .collect();

    ui::embed_colored(title, lines.join("\n"), color)
        .image(format!("attachment://{filename}"))
        .field("⏳ Closes", discord_rel(opened.expires_at), true)
}

pub fn grab_rows(drop_id: i64, slots: &[drops::SlotView]) -> Vec<CreateActionRow> {
    let buttons = slots
        .iter()
        .map(|slot| {
            let tier = RarityTier::parse(&slot.rarity_tier);
            let claimed = slot.claimed_by.is_some();
            let (label, style) = if claimed {
                (format!("✓ {} Taken", slot.slot), ButtonStyle::Secondary)
            } else if ui::rarity_rank(tier) >= ui::rarity_rank(RarityTier::Shiny) {
                (
                    format!("{} Grab {}", ui::rarity_icon(tier), slot.slot),
                    ButtonStyle::Success,
                )
            } else {
                (
                    format!("{} Grab {}", ui::rarity_icon(tier), slot.slot),
                    ButtonStyle::Primary,
                )
            };
            button(format!("grab:{drop_id}:{}", slot.slot), label, style).disabled(claimed)
        })
        .collect();
    vec![row(buttons)]
}

pub async fn rerender(
    state: &AppState,
    drop_id: i64,
    slots: &[drops::SlotView],
    expires_at: chrono::DateTime<chrono::Utc>,
) -> Result<(String, RenderedAsset, CreateEmbed, Vec<CreateActionRow>), BotError> {
    let (img0, img1, img2) = tokio::join!(
        images::load_base(state, slots.first().and_then(|s| s.base_image_url.as_deref())),
        images::load_base(state, slots.get(1).and_then(|s| s.base_image_url.as_deref())),
        images::load_base(state, slots.get(2).and_then(|s| s.base_image_url.as_deref())),
    );
    let mut loaded = [img0, img1, img2].into_iter();
    let mut faces = Vec::new();
    for slot in slots {
        let variant = CardVariant::from_rarity(RarityTier::parse(&slot.rarity_tier))
            .db()
            .to_string();
        faces.push(CardFace {
            character_name: slot.character_name.clone(),
            series_name: slot.series_name.clone(),
            series_id: slot.series_id.clone(),
            rarity: slot.rarity_tier.clone(),
            variant,
            print_number: slot.print_number,
            card_uid: slot.card_uid.clone(),
            base_png: loaded.next().flatten(),
            cosmetics: Cosmetics::default(),
            slot_label: Some(slot.slot as u8),
            claimed: slot.claimed_by.is_some(),
        });
    }
    let faces: [CardFace; 3] = faces
        .try_into()
        .map_err(|_| BotError::user_message("drop is missing a slot"))?;
    let fonts = state.fonts.clone();
    let asset = tokio::task::spawn_blocking(move || {
        crate::engine::renderer::render_drop_strip(&fonts, &faces)
    })
    .await
    .map_err(|err| BotError::user_message(format!("renderer task failed: {err}")))??;
    let opened = drops::OpenDrop {
        drop_id,
        expires_at,
        templates: Vec::new(),
    };
    let content = drop_hype_banner(slots);
    let embed = drop_embed(&opened, slots, asset.filename);
    Ok((content, asset, embed, grab_rows(drop_id, slots)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(num: i16, rarity: &str, claimed: Option<i64>) -> drops::SlotView {
        drops::SlotView {
            slot: num,
            claimed_by: claimed,
            card_uid: claimed.map(|_| "Ab12Cd34".to_string()),
            character_name: "Frieren".to_string(),
            series_id: "aa10bb".to_string(),
            series_name: "Frieren".to_string(),
            base_image_url: None,
            rarity_tier: rarity.to_string(),
            print_number: claimed.map(|_| 1),
        }
    }

    #[test]
    fn hype_banner_tracks_highest_unclaimed_jackpot() {
        let slots = vec![
            slot(1, "standard", None),
            slot(2, "shiny", None),
            slot(3, "event", Some(99)),
        ];
        assert_eq!(highest_unclaimed_rarity(&slots), Some(RarityTier::Shiny));
        assert!(drop_hype_banner(&slots).contains("SHINY"));

        let all_claimed = vec![
            slot(1, "event", Some(1)),
            slot(2, "3d", Some(2)),
            slot(3, "shiny", Some(3)),
        ];
        assert_eq!(highest_unclaimed_rarity(&all_claimed), None);
        assert!(drop_hype_banner(&all_claimed).is_empty());
    }
}
