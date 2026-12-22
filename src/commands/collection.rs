use poise::serenity_prelude::{
    ButtonStyle, CreateActionRow, CreateSelectMenu, CreateSelectMenuKind, CreateSelectMenuOption,
};

use crate::db::cards::{self, CardSort};
use crate::engine::renderer::{CardFace, RenderedAsset};
use crate::error::BotError;
use crate::ids::snowflake_i64;
use crate::images;
use crate::models::{CardVariant, Cosmetics, OutlineMode, OwnedCard, RarityTier};
use crate::state::{AppState, Context};
use crate::ui::{self, button, row};

/// Browse your cards, or inspect one uid.
#[poise::command(prefix_command, slash_command, rename = "cards", aliases("c"))]
pub async fn cards(
    ctx: Context<'_>,
    #[description = "Card uid to inspect"] card: Option<String>,
) -> Result<(), BotError> {
    let owner = snowflake_i64(ctx.author().id.get())?;
    if let Some(uid) = card {
        ctx.defer().await?;
        let view = inspect_reply(&ctx.data().clone(), owner, uid.trim()).await?;
        ctx.send(view.into_reply()).await?;
        return Ok(());
    }
    let reply = inventory_reply(&ctx.data().clone(), owner, 0).await?;
    ctx.send(reply.into_reply()).await?;
    Ok(())
}

/// Render and inspect a card in full detail, and equip cosmetics if you own it.
#[poise::command(prefix_command, slash_command, rename = "inspect", aliases("i", "view"))]
pub async fn inspect(
    ctx: Context<'_>,
    #[description = "8-character card UID to inspect"] uid: String,
) -> Result<(), BotError> {
    ctx.defer().await?;
    let viewer = snowflake_i64(ctx.author().id.get())?;
    let view = inspect_reply(&ctx.data().clone(), viewer, uid.trim()).await?;
    ctx.send(view.into_reply()).await?;
    Ok(())
}

/// Search characters or series in the catalog and preview their cards.
#[poise::command(prefix_command, slash_command, rename = "search", aliases("s"))]
pub async fn search(
    ctx: Context<'_>,
    #[description = "Character name, series name, or 6-character series ID"]
    #[rest]
    query: String,
) -> Result<(), BotError> {
    let viewer = snowflake_i64(ctx.author().id.get())?;
    let view = search_reply(ctx.data(), viewer, &query).await?;
    ctx.send(view.into_reply()).await?;
    Ok(())
}

pub async fn inventory_reply(
    state: &AppState,
    owner: i64,
    page: i64,
) -> Result<ui::View, BotError> {
    inventory_reply_filtered(state, owner, page, CardSort::Newest, "all").await
}

pub async fn inventory_reply_filtered(
    state: &AppState,
    owner: i64,
    page: i64,
    sort: CardSort,
    filter_raw: &str,
) -> Result<ui::View, BotError> {
    let filter = canonical_filter(filter_raw);
    let db_filter = if filter == "all" { None } else { Some(filter) };

    let counts = cards::rarity_breakdown(&state.db, owner).await?;
    let (items, filtered_total) = if sort == CardSort::Newest && db_filter.is_none() {
        cards::inventory(&state.db, owner, page).await?
    } else {
        cards::inventory_filtered(&state.db, owner, page, sort, db_filter).await?
    };
    let total_pages = pages(filtered_total);
    let page = page.clamp(0, total_pages.saturating_sub(1));

    let filter_note = if filter == "all" {
        String::new()
    } else {
        format!(
            " • Showing **{}** {}",
            ui::format_gold(filtered_total),
            filter_badge(filter)
        )
    };
    let summary = format!(
        "**{}** cards • ♛ {} · ◈ {} · ★ {} · ❖ {} · ✦ {}{}",
        ui::format_gold(counts.total),
        counts.event,
        counts.three_d,
        counts.shiny,
        counts.rare,
        counts.standard,
        filter_note
    );

    let mut lines = vec![summary, String::new()];
    if items.is_empty() {
        if filter == "all" {
            lines.push("Your vault is empty. Summon cards with `fd` or `/drop`!".into());
        } else {
            lines.push(format!(
                "No **{}** cards in your vault yet. Click **{}** to cycle filters.",
                filter_badge(filter),
                filter_button_label(filter)
            ));
        }
    } else {
        for card in &items {
            let tier = RarityTier::parse(&card.rarity_tier);
            let hold = match card.hold_kind.as_deref() {
                Some("trade") => " • 🔒 trade".to_string(),
                Some("market") => " • 🏪 market".to_string(),
                Some(other) => format!(" • 🔒 {other}"),
                None => String::new(),
            };
            lines.push(format!(
                "{} `{}` **{}** — *{}* (`{}`) • `#{}`{}",
                ui::rarity_icon(tier),
                card.card_uid,
                card.character_name,
                ui::trunc(&card.series_name, 28),
                card.series_id,
                card.print_number,
                hold
            ));
        }
    }

    let albums = cards::albums(&state.db, owner).await?;
    if !albums.is_empty() {
        lines.push(String::new());
        let preview = albums
            .iter()
            .take(5)
            .map(|a| format!("`#{}` **{}** ({})", a.album_id, a.name, a.cards))
            .collect::<Vec<_>>()
            .join("  •  ");
        lines.push(format!("📚 **Albums:** {preview}"));
    }

    // Strict max 5 action rows:
    // Row 0: Prev, Next, Cosmetics, Menu
    // Row 1: Sort Newest, Rarest, Print #, Filter cycle
    // Row 2 (if items): Inspect select menu
    // Row 3 (if albums): Album select menu
    // Row 4: New album (+ Add to album)
    let mut components = vec![
        nav_row(owner, page, total_pages, sort, filter),
        sort_filter_row(owner, sort, filter),
    ];
    if !items.is_empty() {
        components.push(select_row(owner, page, &items));
    }
    if !albums.is_empty() {
        components.push(album_select_row(owner, &albums));
    }
    let mut album_buttons = vec![button(
        format!("album:{owner}:create"),
        "New album",
        ButtonStyle::Secondary,
    )];
    if !items.is_empty() && !albums.is_empty() {
        album_buttons.push(button(
            format!("album:{owner}:add"),
            "Add to album",
            ButtonStyle::Secondary,
        ));
    }
    components.push(row(album_buttons));

    Ok(ui::View::new(ui::embed(
        format!(
            "🃏 Card Vault • Page {}/{} ({})",
            page + 1,
            total_pages,
            sort.label()
        ),
        lines.join("\n"),
    ))
    .components(components))
}

pub async fn cosmetics_reply(
    state: &AppState,
    owner: i64,
    page: i64,
) -> Result<ui::View, BotError> {
    let (items, total) = cards::user_cosmetics(&state.db, owner, page).await?;
    let total_pages =
        ((total.max(1) + cards::COSMETICS_PAGE_SIZE - 1) / cards::COSMETICS_PAGE_SIZE).max(1);
    let page = page.clamp(0, total_pages.saturating_sub(1));
    let body = if items.is_empty() {
        "You do not own any cosmetics yet. Complete quests that award boxes to roll frames, filters, 3D effects & fonts!"
            .to_string()
    } else {
        items
            .iter()
            .map(|c| {
                let tier = RarityTier::parse(&c.rarity);
                format!(
                    "{} `{}` • **{}** ({}) — {}",
                    ui::rarity_icon(tier),
                    c.cosmetic_id,
                    c.name,
                    c.kind,
                    ui::rarity_badge(tier)
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let nav = row(vec![
        button(
            format!("coslist:{owner}:{}", page.saturating_sub(1)),
            "Prev",
            ButtonStyle::Secondary,
        )
        .disabled(page <= 0),
        button(
            format!("coslist:{owner}:{}", page + 1),
            "Next",
            ButtonStyle::Secondary,
        )
        .disabled(page + 1 >= total_pages),
        button(
            format!("hub:{owner}:cards"),
            "Back to cards",
            ButtonStyle::Primary,
        ),
    ]);
    Ok(ui::View::new(ui::embed(
        format!("✨ Cosmetics Wardrobe • {}/{}", page + 1, total_pages),
        format!("{body}\n\n**{}** cosmetics owned", ui::format_gold(total)),
    ))
    .components(vec![nav]))
}

pub async fn album_reply(
    state: &AppState,
    owner: i64,
    album_id: i64,
) -> Result<ui::View, BotError> {
    let (name, items) = cards::album_detail(&state.db, owner, album_id).await?;
    let body = if items.is_empty() {
        "This album is empty. Use **Add card** to place cards here.".to_string()
    } else {
        items
            .iter()
            .enumerate()
            .map(|(idx, card)| {
                let tier = RarityTier::parse(&card.rarity_tier);
                format!(
                    "**{}.** {} `{}` **{}** — *{}* (`{}`) • `#{}`",
                    idx + 1,
                    ui::rarity_icon(tier),
                    card.card_uid,
                    card.character_name,
                    ui::trunc(&card.series_name, 26),
                    card.series_id,
                    card.print_number
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut components = Vec::new();
    if !items.is_empty() {
        components.push(select_row(owner, 0, &items));
    }
    let mut actions = vec![button(
        format!("album:{owner}:addone:{album_id}"),
        "Add card",
        ButtonStyle::Primary,
    )];
    if !items.is_empty() {
        actions.push(button(
            format!("album:{owner}:rem:{album_id}"),
            "Remove card",
            ButtonStyle::Secondary,
        ));
    }
    actions.push(button(
        format!("album:{owner}:del:{album_id}"),
        "Delete album",
        ButtonStyle::Danger,
    ));
    actions.push(button(
        format!("hub:{owner}:cards"),
        "Back to cards",
        ButtonStyle::Secondary,
    ));
    components.push(row(actions));
    Ok(ui::View::new(ui::embed(
        format!("📚 Album #{album_id} • {name}"),
        format!("{body}\n\n**{}** card(s) in binder", items.len()),
    ))
    .components(components))
}

pub async fn inspect_reply(
    state: &AppState,
    viewer: i64,
    card_uid: &str,
) -> Result<ui::View, BotError> {
    let Some(card) = cards::find_card(&state.db, card_uid).await? else {
        return Ok(ui::View::new(ui::embed(
            "Missing Card",
            format!("No card exists with UID `{card_uid}`."),
        )));
    };
    let asset = render_owned(state, &card).await?;
    let tier = RarityTier::parse(&card.rarity_tier);
    let variant = CardVariant::parse(&card.variant);
    let cosmetics = &card.cosmetics.0;

    let low_print = if card.print_number <= 10 {
        " ✨ **Low Print**"
    } else {
        ""
    };
    let hold_line = match (card.hold_kind.as_deref(), card.hold_ref.as_deref()) {
        (Some("trade"), Some(ref_id)) => format!("\n🔒 *Locked in active trade `{ref_id}`.*"),
        (Some("trade"), None) => "\n🔒 *Currently locked in an active trade.*".to_string(),
        (Some("market"), Some(ref_id)) => format!("\n🏪 *Listed on the market (`#{ref_id}`).*"),
        (Some("market"), None) => "\n🏪 *Currently listed on the market.*".to_string(),
        _ => String::new(),
    };
    let media_label = if asset.is_animated {
        "🎬 Animated GIF"
    } else {
        "🖼️ Static PNG"
    };

    let details_field = format!(
        "**Rarity:** {}\n\
         **Variant:** {}\n\
         **Print:** `#{}`{}\n\
         **Render:** {}\n\
         **Owner:** <@{}>",
        ui::rarity_badge(tier),
        variant.as_str(),
        card.print_number,
        low_print,
        media_label,
        card.owner_id,
    );

    let text_style = match cosmetics.text_color_hex.as_deref() {
        Some(hex) => format!("`{hex}` • {}", cosmetics.outline_mode.as_str()),
        None => format!("Default • {}", cosmetics.outline_mode.as_str()),
    };
    let cosmetics_field = format!(
        "**Frame:** `{}`\n\
         **Filter:** `{}`\n\
         **3D Effect:** `{}`\n\
         **Font:** `{}`\n\
         **Text Style:** {}",
        cosmetics.frame_id.as_deref().unwrap_or("none"),
        cosmetics.filter_id.as_deref().unwrap_or("none"),
        cosmetics.effect_3d_id.as_deref().unwrap_or("none"),
        cosmetics.font_family.as_deref().unwrap_or("default"),
        text_style,
    );

    let embed = ui::embed_colored(
        format!(
            "{} {} ({})",
            ui::rarity_icon(tier),
            card.character_name,
            card.card_uid
        ),
        format!("*{}* (`{}`){}", card.series_name, card.series_id, hold_line),
        ui::rarity_color_u32(tier),
    )
    .field("🃏 Card Details", details_field, true)
    .field("✨ Equipped Cosmetics", cosmetics_field, true)
    .image(format!("attachment://{}", asset.filename));

    let mut rows = Vec::new();
    if card.owner_id == viewer {
        let owned_cos = cards::owned_cosmetics_for_select(&state.db, viewer, 25).await?;
        if !owned_cos.is_empty() {
            rows.push(cosmetic_select_row(
                viewer,
                &card.card_uid,
                cosmetics,
                &owned_cos,
            ));
        }
        rows.push(row(vec![
            button(
                format!("cos:{viewer}:{}:frame", card.card_uid),
                "Frame",
                ButtonStyle::Secondary,
            ),
            button(
                format!("cos:{viewer}:{}:filter", card.card_uid),
                "Filter",
                ButtonStyle::Secondary,
            ),
            button(
                format!("cos:{viewer}:{}:effect", card.card_uid),
                "3D",
                ButtonStyle::Secondary,
            ),
            button(
                format!("cos:{viewer}:{}:font", card.card_uid),
                "Font",
                ButtonStyle::Secondary,
            ),
            button(
                format!("cos:{viewer}:{}:style", card.card_uid),
                "Text",
                ButtonStyle::Secondary,
            ),
        ]));
        let has_any_cosmetic = has_custom_cosmetics(cosmetics);
        rows.push(row(vec![
            button(
                format!("hub:{viewer}:cards"),
                "Back to cards",
                ButtonStyle::Secondary,
            ),
            button(
                format!("coslist:{viewer}:0"),
                "My cosmetics",
                ButtonStyle::Secondary,
            ),
            button(
                format!("cosclear:{viewer}:{}", card.card_uid),
                "Clear all",
                ButtonStyle::Danger,
            )
            .disabled(!has_any_cosmetic),
        ]));
    } else {
        rows.push(row(vec![
            button(
                format!("hub:{viewer}:cards"),
                "My cards",
                ButtonStyle::Secondary,
            ),
            button(format!("hub:{viewer}:home"), "Menu", ButtonStyle::Secondary),
        ]));
    }

    Ok(ui::View::new(embed)
        .file(asset.bytes, asset.filename)
        .components(rows))
}

pub async fn search_reply(
    state: &AppState,
    viewer: i64,
    query: &str,
) -> Result<ui::View, BotError> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Err(BotError::user_message(
            "enter a character name, series title, or 6-character series ID",
        ));
    }
    let hits = cards::search(&state.db, trimmed).await?;
    let body = if hits.is_empty() {
        format!("No characters or series matched `{trimmed}`.")
    } else {
        hits.iter()
            .map(|hit| {
                let tier = RarityTier::parse(&hit.rarity_tier);
                format!(
                    "`[{}]` **{}** — *{}* (`{}`)",
                    ui::rarity_badge(tier),
                    hit.character_name,
                    hit.series_name,
                    hit.series_id,
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    let mut components = Vec::new();
    if !hits.is_empty() {
        let options = hits
            .iter()
            .take(25)
            .map(|hit| {
                let tier = RarityTier::parse(&hit.rarity_tier);
                CreateSelectMenuOption::new(
                    ui::trunc(
                        &format!("{} {}", ui::rarity_icon(tier), hit.character_name),
                        100,
                    ),
                    hit.template_id.to_string(),
                )
                .description(ui::trunc(
                    &format!(
                        "{} • {} ({})",
                        ui::rarity_badge(tier),
                        hit.series_name,
                        hit.series_id
                    ),
                    100,
                ))
            })
            .collect();
        components.push(CreateActionRow::SelectMenu(
            CreateSelectMenu::new(
                format!("srchsel:{viewer}"),
                CreateSelectMenuKind::String { options },
            )
            .placeholder("🔍 Preview a character card..."),
        ));
    }
    components.push(row(vec![
        button(
            format!("hub:{viewer}:search"),
            "New search",
            ButtonStyle::Primary,
        ),
        button(format!("hub:{viewer}:home"), "Menu", ButtonStyle::Secondary),
    ]));

    Ok(ui::View::new(ui::embed(
        format!("🔍 Catalog Search • {}", ui::trunc(trimmed, 48)),
        body,
    ))
    .components(components))
}

pub async fn preview_template_reply(
    state: &AppState,
    viewer: i64,
    template_id: i64,
) -> Result<ui::View, BotError> {
    let Some(tpl) = cards::find_template(&state.db, template_id).await? else {
        return Err(BotError::user_message("that character template was not found"));
    };
    let tier = RarityTier::parse(&tpl.rarity_tier);
    let variant = CardVariant::from_rarity(tier);
    let face = CardFace {
        character_name: tpl.character_name.clone(),
        series_name: tpl.series_name.clone(),
        series_id: tpl.series_id.clone(),
        rarity: tpl.rarity_tier.clone(),
        variant: variant.db().to_string(),
        print_number: None,
        card_uid: None,
        base_png: images::load_base(state, tpl.base_image_url.as_deref()).await,
        cosmetics: Cosmetics::default(),
        slot_label: None,
        claimed: false,
    };
    let fonts = state.fonts.clone();
    let asset =
        tokio::task::spawn_blocking(move || crate::engine::renderer::render_card(&fonts, &face))
            .await
            .map_err(|err| BotError::user_message(format!("renderer task failed: {err}")))??;

    let embed = ui::embed_colored(
        format!(
            "{} {} • Catalog Preview",
            ui::rarity_icon(tier),
            tpl.character_name
        ),
        format!(
            "*{}* (`{}`)\n**Rarity:** {}  •  **Variant:** {}",
            tpl.series_name,
            tpl.series_id,
            ui::rarity_badge(tier),
            variant.as_str()
        ),
        ui::rarity_color_u32(tier),
    )
    .image(format!("attachment://{}", asset.filename));

    let components = vec![row(vec![
        button(
            format!("hub:{viewer}:search"),
            "Search again",
            ButtonStyle::Primary,
        ),
        button(format!("hub:{viewer}:home"), "Menu", ButtonStyle::Secondary),
    ])];

    Ok(ui::View::new(embed)
        .file(asset.bytes, asset.filename)
        .components(components))
}

pub async fn render_owned(state: &AppState, card: &OwnedCard) -> Result<RenderedAsset, BotError> {
    let face = CardFace {
        character_name: card.character_name.clone(),
        series_name: card.series_name.clone(),
        series_id: card.series_id.clone(),
        rarity: card.rarity_tier.clone(),
        variant: card.variant.clone(),
        print_number: Some(card.print_number),
        card_uid: Some(card.card_uid.clone()),
        base_png: images::load_base(state, card.base_image_url.as_deref()).await,
        cosmetics: card.cosmetics.0.clone(),
        slot_label: None,
        claimed: false,
    };
    let fonts = state.fonts.clone();
    tokio::task::spawn_blocking(move || crate::engine::renderer::render_card(&fonts, &face))
        .await
        .map_err(|err| BotError::user_message(format!("renderer task failed: {err}")))?
}

pub async fn toggle_cosmetic(
    state: &AppState,
    owner: i64,
    card_uid: &str,
    cosmetic_id: &str,
) -> Result<bool, BotError> {
    let Some(card) = cards::find_card(&state.db, card_uid).await? else {
        return Err(BotError::user_message("that card does not exist"));
    };
    if card.owner_id != owner {
        return Err(BotError::user_message("that card is not yours"));
    }
    let Some(owned_cos) = cards::find_owned_cosmetic(&state.db, owner, cosmetic_id).await? else {
        return Err(BotError::user_message(format!(
            "you do not own cosmetic `{cosmetic_id}`"
        )));
    };
    let mut cosmetics = card.cosmetics.0.clone();
    let slot = match owned_cos.kind.as_str() {
        "frame" => &mut cosmetics.frame_id,
        "filter" => &mut cosmetics.filter_id,
        "effect_3d" => &mut cosmetics.effect_3d_id,
        "font" => &mut cosmetics.font_family,
        _ => return Err(BotError::user_message("unsupported cosmetic kind")),
    };
    let equipped = if slot.as_deref() == Some(cosmetic_id) {
        *slot = None;
        false
    } else {
        *slot = Some(cosmetic_id.to_string());
        true
    };
    cards::update_cosmetics(&state.db, owner, card_uid, cosmetics, equipped).await?;
    Ok(equipped)
}

pub async fn clear_cosmetics(
    state: &AppState,
    owner: i64,
    card_uid: &str,
) -> Result<(), BotError> {
    let Some(card) = cards::find_card(&state.db, card_uid).await? else {
        return Err(BotError::user_message("that card does not exist"));
    };
    if card.owner_id != owner {
        return Err(BotError::user_message("that card is not yours"));
    }
    cards::update_cosmetics(&state.db, owner, card_uid, Cosmetics::default(), false).await
}

pub async fn apply_field(
    state: &AppState,
    owner: i64,
    card_uid: &str,
    field: &str,
    value: &str,
) -> Result<Cosmetics, BotError> {
    let Some(card) = cards::find_card(&state.db, card_uid).await? else {
        return Err(BotError::user_message("that card does not exist"));
    };
    if card.owner_id != owner {
        return Err(BotError::user_message("that card is not yours"));
    }
    let mut cosmetics = card.cosmetics.0.clone();
    let cleared = value.trim() == "-" || value.trim().is_empty();
    let bump_quest = should_bump_cosmetic_quest(field, value);
    match field {
        "frame" => {
            cosmetics.frame_id = if cleared {
                None
            } else {
                Some(value.trim().to_string())
            }
        }
        "filter" => {
            cosmetics.filter_id = if cleared {
                None
            } else {
                Some(value.trim().to_string())
            }
        }
        "effect" => {
            cosmetics.effect_3d_id = if cleared {
                None
            } else {
                Some(value.trim().to_string())
            }
        }
        "font" => {
            cosmetics.font_family = if cleared {
                None
            } else {
                Some(value.trim().to_string())
            }
        }
        "style" => {
            apply_style_input(&mut cosmetics, value)?;
        }
        _ => return Err(BotError::user_message("unknown cosmetic field")),
    }
    cards::update_cosmetics(&state.db, owner, card_uid, cosmetics.clone(), bump_quest).await?;
    Ok(cosmetics)
}

pub fn apply_style_input(cosmetics: &mut Cosmetics, value: &str) -> Result<(), BotError> {
    let mut parts = value.split_whitespace();
    let Some(first) = parts.next() else {
        return Ok(());
    };
    let second = parts.next();
    if second.is_none()
        && matches!(
            first.to_ascii_lowercase().as_str(),
            "black" | "white" | "none"
        )
    {
        cosmetics.outline_mode = OutlineMode::parse(first);
        return Ok(());
    }
    if first == "-" {
        cosmetics.text_color_hex = None;
    } else {
        if crate::models::parse_hex_color(first).is_none() {
            return Err(BotError::user_message("color must look like `#ffcc00`"));
        }
        cosmetics.text_color_hex = Some(first.to_string());
    }
    if let Some(outline) = second {
        cosmetics.outline_mode = OutlineMode::parse(outline);
    }
    Ok(())
}

pub fn should_bump_cosmetic_quest(field: &str, value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed == "-" {
        return false;
    }
    matches!(field, "frame" | "filter" | "effect" | "font")
}

fn has_custom_cosmetics(cos: &Cosmetics) -> bool {
    cos.frame_id.is_some()
        || cos.filter_id.is_some()
        || cos.effect_3d_id.is_some()
        || cos.font_family.is_some()
        || cos.text_color_hex.is_some()
        || cos.outline_mode != OutlineMode::Black
}

fn is_cosmetic_equipped(cos: &Cosmetics, kind: &str, id: &str) -> bool {
    match kind {
        "frame" => cos.frame_id.as_deref() == Some(id),
        "filter" => cos.filter_id.as_deref() == Some(id),
        "effect_3d" => cos.effect_3d_id.as_deref() == Some(id),
        "font" => cos.font_family.as_deref() == Some(id),
        _ => false,
    }
}

fn cosmetic_select_row(
    owner: i64,
    card_uid: &str,
    equipped_cos: &Cosmetics,
    owned: &[cards::OwnedCosmetic],
) -> CreateActionRow {
    let options = owned
        .iter()
        .take(25)
        .map(|c| {
            let tier = RarityTier::parse(&c.rarity);
            let equipped = is_cosmetic_equipped(equipped_cos, &c.kind, &c.cosmetic_id);
            let label = if equipped {
                ui::trunc(&format!("✓ {} ({})", c.name, c.kind), 100)
            } else {
                ui::trunc(
                    &format!("{} {} ({})", ui::rarity_icon(tier), c.name, c.kind),
                    100,
                )
            };
            let desc = if equipped {
                ui::trunc(
                    &format!(
                        "Equipped • Select to unequip {} ({})",
                        c.cosmetic_id,
                        ui::rarity_badge(tier)
                    ),
                    100,
                )
            } else {
                ui::trunc(
                    &format!(
                        "Equip {} • {}",
                        c.cosmetic_id,
                        ui::rarity_badge(tier)
                    ),
                    100,
                )
            };
            CreateSelectMenuOption::new(label, c.cosmetic_id.clone()).description(desc)
        })
        .collect();
    CreateActionRow::SelectMenu(
        CreateSelectMenu::new(
            format!("cossel:{owner}:{card_uid}"),
            CreateSelectMenuKind::String { options },
        )
        .placeholder("✨ Quick-equip or toggle an owned cosmetic..."),
    )
}

fn canonical_filter(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "rare" => "rare",
        "shiny" => "shiny",
        "3d" => "3d",
        "event" => "event",
        "standard" => "standard",
        _ => "all",
    }
}

fn next_filter(current: &str) -> &'static str {
    match current {
        "all" => "rare",
        "rare" => "shiny",
        "shiny" => "3d",
        "3d" => "event",
        "event" => "all",
        _ => "all",
    }
}

fn filter_badge(filter: &str) -> &'static str {
    match filter {
        "rare" => "❖ Rare",
        "shiny" => "★ Shiny",
        "3d" => "◈ 3D",
        "event" => "♛ Event",
        "standard" => "✦ Standard",
        _ => "All",
    }
}

fn filter_button_label(filter: &str) -> &'static str {
    match filter {
        "rare" => "Filter: ❖ Rare",
        "shiny" => "Filter: ★ Shiny",
        "3d" => "Filter: ◈ 3D",
        "event" => "Filter: ♛ Event",
        "standard" => "Filter: ✦ Standard",
        _ => "Filter: All",
    }
}

fn nav_row(owner: i64, page: i64, pages: i64, sort: CardSort, filter: &str) -> CreateActionRow {
    let sc = sort.code();
    row(vec![
        button(
            format!("inv:{owner}:{sc}:{filter}:{}", page.saturating_sub(1)),
            "Prev",
            ButtonStyle::Secondary,
        )
        .disabled(page <= 0),
        button(
            format!("inv:{owner}:{sc}:{filter}:{}", page + 1),
            "Next",
            ButtonStyle::Secondary,
        )
        .disabled(page + 1 >= pages),
        button(
            format!("coslist:{owner}:0"),
            "Cosmetics",
            ButtonStyle::Secondary,
        ),
        button(format!("hub:{owner}:home"), "Menu", ButtonStyle::Primary),
    ])
}

fn sort_filter_row(owner: i64, sort: CardSort, filter: &str) -> CreateActionRow {
    let style_for = |target: CardSort| {
        if sort == target {
            ButtonStyle::Primary
        } else {
            ButtonStyle::Secondary
        }
    };
    let filter_style = if filter == "all" {
        ButtonStyle::Secondary
    } else {
        ButtonStyle::Primary
    };
    let cycled = next_filter(filter);
    let sc = sort.code();
    row(vec![
        button(
            format!("inv:{owner}:n:{filter}:0"),
            "Newest",
            style_for(CardSort::Newest),
        ),
        button(
            format!("inv:{owner}:r:{filter}:0"),
            "Rarest",
            style_for(CardSort::Rarest),
        ),
        button(
            format!("inv:{owner}:p:{filter}:0"),
            "Print #",
            style_for(CardSort::Print),
        ),
        button(
            format!("inv:{owner}:{sc}:{cycled}:0"),
            filter_button_label(filter),
            filter_style,
        ),
    ])
}

fn album_select_row(owner: i64, albums: &[cards::AlbumRow]) -> CreateActionRow {
    let options = albums
        .iter()
        .take(25)
        .map(|album| {
            CreateSelectMenuOption::new(
                ui::trunc(&format!("{} ({} cards)", album.name, album.cards), 100),
                album.album_id.to_string(),
            )
            .description(format!("Album #{}", album.album_id))
        })
        .collect();
    CreateActionRow::SelectMenu(
        CreateSelectMenu::new(
            format!("albsel:{owner}"),
            CreateSelectMenuKind::String { options },
        )
        .placeholder("📚 Open an album"),
    )
}

fn select_row(owner: i64, page: i64, items: &[OwnedCard]) -> CreateActionRow {
    let options = items
        .iter()
        .take(25)
        .map(|card| {
            let tier = RarityTier::parse(&card.rarity_tier);
            CreateSelectMenuOption::new(
                ui::trunc(
                    &format!(
                        "{} {} #{}",
                        ui::rarity_icon(tier),
                        card.character_name,
                        card.print_number
                    ),
                    100,
                ),
                card.card_uid.clone(),
            )
            .description(ui::trunc(
                &format!(
                    "{} · {} · {}",
                    ui::rarity_badge(tier),
                    card.series_name,
                    card.card_uid
                ),
                100,
            ))
        })
        .collect();
    CreateActionRow::SelectMenu(
        CreateSelectMenu::new(
            format!("invsel:{owner}:{page}"),
            CreateSelectMenuKind::String { options },
        )
        .placeholder("🔍 Inspect a card"),
    )
}

fn pages(total: i64) -> i64 {
    ((total.max(1) + cards::PAGE_SIZE - 1) / cards::PAGE_SIZE).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cosmetic_quest_only_bumps_for_non_empty_cosmetic_application() {
        assert!(should_bump_cosmetic_quest("frame", "frame_1"));
        assert!(should_bump_cosmetic_quest("filter", "filter_2"));
        assert!(should_bump_cosmetic_quest("effect", "effect_3d_3"));
        assert!(should_bump_cosmetic_quest("font", "font_4"));
        assert!(!should_bump_cosmetic_quest("frame", "-"));
        assert!(!should_bump_cosmetic_quest("frame", "   "));
        assert!(!should_bump_cosmetic_quest("style", "#ffcc00 black"));
    }

    #[test]
    fn rarity_filter_cycle_loops_cleanly() {
        assert_eq!(next_filter("all"), "rare");
        assert_eq!(next_filter("rare"), "shiny");
        assert_eq!(next_filter("shiny"), "3d");
        assert_eq!(next_filter("3d"), "event");
        assert_eq!(next_filter("event"), "all");
    }

    #[test]
    fn apply_style_input_accepts_hex_and_standalone_outline() {
        let mut cos = Cosmetics::default();
        apply_style_input(&mut cos, "#ffcc00 white").unwrap();
        assert_eq!(cos.text_color_hex.as_deref(), Some("#ffcc00"));
        assert_eq!(cos.outline_mode, OutlineMode::White);

        apply_style_input(&mut cos, "none").unwrap();
        assert_eq!(cos.text_color_hex.as_deref(), Some("#ffcc00"));
        assert_eq!(cos.outline_mode, OutlineMode::None);

        apply_style_input(&mut cos, "- black").unwrap();
        assert_eq!(cos.text_color_hex, None);
        assert_eq!(cos.outline_mode, OutlineMode::Black);

        assert!(apply_style_input(&mut cos, "notacolor").is_err());
    }
}
