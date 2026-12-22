use std::time::Instant;

use poise::serenity_prelude::{
    ButtonStyle, ChannelId, ComponentInteraction, ComponentInteractionDataKind, CreateActionRow,
    CreateAttachment, CreateInputText, CreateInteractionResponse,
    CreateInteractionResponseFollowup, CreateInteractionResponseMessage, CreateMessage, CreateModal,
    EditAttachments, EditInteractionResponse, InputTextStyle, Interaction, ModalInteraction,
};
use poise::FrameworkContext;

use crate::commands::{admin, collection, drop, economy, hub, quests, social};
use crate::db::events::EventClaimOutcome;
use crate::db::{self, cards, cup, drops, economy as econ, guild};
use crate::error::BotError;
use crate::ids::{parse_card_list, snowflake_i64};
use crate::models::RarityTier;
use crate::state::{AppState, CupTicket};
use crate::ui::{self, button};

pub async fn on_interaction(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &Interaction,
) -> Result<(), BotError> {
    match interaction {
        Interaction::Component(component) => on_component(ctx, component).await,
        Interaction::Modal(modal) => on_modal(ctx, modal).await,
        _ => Ok(()),
    }
}

async fn on_component(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
) -> Result<(), BotError> {
    let state = ctx.user_data;
    let user_id = interaction.user.id.get();
    if let Err(err) = state.hit_rate_limit(user_id) {
        return ephemeral(ctx, interaction, &err).await;
    }
    let id = interaction.data.custom_id.clone();
    let parts: Vec<&str> = id.split(':').collect();
    let result = match parts.as_slice() {
        ["grab", drop_id, slot] => grab(ctx, interaction, drop_id, slot).await,
        ["hub", owner, action] => hub_action(ctx, interaction, owner, action, "0").await,
        ["hub", owner, action, arg] => hub_action(ctx, interaction, owner, action, arg).await,
        ["inv", owner, sort, filter, page] => {
            let owner_id = owned(interaction, owner)?;
            let sort = cards::CardSort::from_code(sort);
            let page: i64 = page.parse().unwrap_or(0);
            let reply =
                collection::inventory_reply_filtered(state, owner_id, page, sort, filter).await?;
            update_view(ctx, interaction, reply).await
        }
        ["invsel", owner, _] => inspect_selected(ctx, interaction, owner).await,
        ["albsel", owner] => album_selected(ctx, interaction, owner).await,
        ["cossel", owner, card_uid] => cosmetic_selected(ctx, interaction, owner, card_uid).await,
        ["cosclear", owner, card_uid] => cosmetic_clear(ctx, interaction, owner, card_uid).await,
        ["srchsel", owner] => search_preview_selected(ctx, interaction, owner).await,
        ["coslist", owner, page] => {
            let owner_id = owned(interaction, owner)?;
            let page: i64 = page.parse().unwrap_or(0);
            let reply = collection::cosmetics_reply(state, owner_id, page).await?;
            update_view(ctx, interaction, reply).await
        }
        ["lb", owner, tab] => {
            let owner_id = owned(interaction, owner)?;
            let view = social::leaderboard_view(state, owner_id, tab).await?;
            update_view(ctx, interaction, view).await
        }
        ["help", owner, cat] => {
            let owner_id = owned(interaction, owner)?;
            update_view(ctx, interaction, hub::help_view(owner_id, cat)).await
        }
        ["trade", trade_id, action] => trade_action(ctx, interaction, trade_id, action).await,
        ["quest", owner, action] => quest_action(ctx, interaction, owner, action, None).await,
        ["quest", owner, "claim", quest_id] => {
            quest_action(ctx, interaction, owner, "claim", Some(quest_id)).await
        }
        ["mkt", owner, action] => market_action(ctx, interaction, owner, action, None, 0).await,
        ["mkt", owner, action, arg] => {
            market_action(ctx, interaction, owner, action, Some(arg), 0).await
        }
        ["mkt", owner, action, arg, page] => {
            let page: i64 = page.parse().unwrap_or(0);
            market_action(ctx, interaction, owner, action, Some(arg), page).await
        }
        ["admin", owner, action] => admin_action(ctx, interaction, owner, action).await,
        ["cup", owner, "join"] => cup_join(ctx, interaction, owner).await,
        ["cup", owner, "leave"] => cup_leave(ctx, interaction, owner).await,
        ["event", owner, "claim"] => event_claim(ctx, interaction, owner).await,
        ["album", owner, "add"] => {
            owned(interaction, owner)?;
            modal(
                ctx,
                interaction,
                &format!("m:albumput:{owner}"),
                "Add to album",
                "Album id and card uid",
                "12 Ab12Cd34",
                "pair",
            )
            .await
        }
        ["album", owner, "addone", album_id] => {
            owned(interaction, owner)?;
            modal(
                ctx,
                interaction,
                &format!("m:albumadd:{owner}:{album_id}"),
                "Add card to album",
                "Card uid",
                "Ab12Cd34",
                "card_uid",
            )
            .await
        }
        ["album", owner, "rem", album_id] => {
            owned(interaction, owner)?;
            modal(
                ctx,
                interaction,
                &format!("m:albumrem:{owner}:{album_id}"),
                "Remove card from album",
                "Card uid",
                "Ab12Cd34",
                "card_uid",
            )
            .await
        }
        ["album", owner, "del", album_id] => {
            let owner_id = owned(interaction, owner)?;
            let album_id: i64 = album_id.parse().unwrap_or(0);
            cards::delete_album(&state.db, owner_id, album_id).await?;
            let reply = collection::inventory_reply(state, owner_id, 0)
                .await?
                .content(format!("Deleted album #{album_id}."));
            update_view(ctx, interaction, reply).await
        }
        ["album", owner, "create"] => {
            owned(interaction, owner)?;
            modal(
                ctx,
                interaction,
                &format!("m:album:{owner}"),
                "New album",
                "Name",
                "Album name",
                "name",
            )
            .await
        }
        ["cos", owner, card_uid, field] => {
            owned(interaction, owner)?;
            let (label, placeholder) = match *field {
                "style" => ("Color and outline", "#ffcc00 black"),
                _ => ("Cosmetic id", "frame_1 or - to clear"),
            };
            modal(
                ctx,
                interaction,
                &format!("m:cos:{owner}:{card_uid}:{field}"),
                "Customize card",
                label,
                placeholder,
                "value",
            )
            .await
        }
        _ => Ok(()),
    };
    if let Err(err) = result {
        ephemeral(ctx, interaction, &err).await?;
    }
    Ok(())
}

async fn on_modal(
    ctx: FrameworkContext<'_, AppState, BotError>,
    modal: &ModalInteraction,
) -> Result<(), BotError> {
    let state = ctx.user_data;
    let user_id = modal.user.id.get();
    if let Err(err) = state.hit_rate_limit(user_id) {
        return modal_ephemeral(ctx, modal, &err).await;
    }
    let value = first_input(modal);
    let parts: Vec<&str> = modal.data.custom_id.split(':').collect();
    let result = match parts.as_slice() {
        ["m", "search", owner] => {
            let owner_id = owned_id(modal.user.id.get(), owner)?;
            let view = collection::search_reply(state, owner_id, &value).await?;
            modal
                .create_response(
                    ctx.serenity_context,
                    CreateInteractionResponse::Message(view.into_message()),
                )
                .await?;
            Ok(())
        }
        ["m", "list", owner] => {
            let owner_id = owned_id(modal.user.id.get(), owner)?;
            let mut fields = value.split_whitespace();
            let uid = fields.next().unwrap_or("").to_string();
            let price: i64 = fields
                .next()
                .unwrap_or("0")
                .parse()
                .map_err(|_| BotError::user_message("price must be a whole number of Gold"))?;
            let listing =
                econ::list_card(&state.db, owner_id, &uid, price, state.config.trade_gate).await?;
            modal_embed(
                ctx,
                modal,
                "🏪 Card Listed",
                &format!(
                    "Listing `#{listing}` (`{uid}`) is now live for **{}** Gold.",
                    ui::format_gold(price)
                ),
            )
            .await
        }
        ["m", "listcos", owner] => {
            let owner_id = owned_id(modal.user.id.get(), owner)?;
            let mut fields = value.split_whitespace();
            let cosmetic_id = fields.next().unwrap_or("").to_string();
            let price: i64 = fields
                .next()
                .unwrap_or("0")
                .parse()
                .map_err(|_| BotError::user_message("price must be a whole number of Gold"))?;
            let listing = econ::list_cosmetic(
                &state.db,
                owner_id,
                &cosmetic_id,
                price,
                state.config.trade_gate,
            )
            .await?;
            modal_embed(
                ctx,
                modal,
                "🏪 Cosmetic Listed",
                &format!(
                    "Cosmetic listing `#{listing}` (`{cosmetic_id}`) is now live for **{}** Gold.",
                    ui::format_gold(price)
                ),
            )
            .await
        }
        ["m", "tadd", trade_id, user] => {
            let user_id = owned_id(modal.user.id.get(), user)?;
            let row =
                econ::add_cards(&state.db, trade_id, user_id, &parse_card_list(&value)).await?;
            refresh_trade(ctx, modal, &row).await
        }
        ["m", "trem", trade_id, user] => {
            let user_id = owned_id(modal.user.id.get(), user)?;
            let uid = value.split_whitespace().next().unwrap_or("").trim();
            let row = econ::remove_card(&state.db, trade_id, user_id, uid).await?;
            refresh_trade(ctx, modal, &row).await
        }
        ["m", "tgold", trade_id, user] => {
            let user_id = owned_id(modal.user.id.get(), user)?;
            let gold: i64 = value
                .trim()
                .parse()
                .map_err(|_| BotError::user_message("enter a whole number of Gold"))?;
            let row = econ::set_gold(&state.db, trade_id, user_id, gold).await?;
            refresh_trade(ctx, modal, &row).await
        }
        ["m", "cos", owner, card_uid, field] => {
            let owner_id = owned_id(modal.user.id.get(), owner)?;
            modal
                .create_response(ctx.serenity_context, CreateInteractionResponse::Acknowledge)
                .await?;
            let outcome: Result<(), BotError> = async {
                collection::apply_field(state, owner_id, card_uid, field, &value).await?;
                let reply = collection::inspect_reply(state, owner_id, card_uid).await?;
                modal
                    .edit_response(ctx.serenity_context, reply.into_edit())
                    .await?;
                Ok(())
            }
            .await;
            if let Err(err) = outcome {
                modal_followup_err(ctx, modal, &err).await?;
            }
            Ok(())
        }
        ["m", "series", guild, user] => {
            owned_id(modal.user.id.get(), user)?;
            if !can_manage_modal(modal) {
                return modal_ephemeral(
                    ctx,
                    modal,
                    &BotError::user_message("you need Manage Server"),
                )
                .await;
            }
            let guild_id: i64 = guild.parse().unwrap_or(0);
            let saved = guild::set_series(
                &state.db,
                guild_id,
                &value,
                state.config.series_boost,
                chrono::Duration::seconds(state.config.series_change_cooldown.as_secs() as i64),
            )
            .await?;
            modal
                .create_response(
                    ctx.serenity_context,
                    CreateInteractionResponse::Message(
                        CreateInteractionResponseMessage::new().embed(admin::settings_embed(&saved)),
                    ),
                )
                .await?;
            Ok(())
        }
        ["m", "albumput", owner] => {
            let owner_id = owned_id(modal.user.id.get(), owner)?;
            let mut parts = value.split_whitespace();
            let album_id: i64 = parts
                .next()
                .unwrap_or("0")
                .parse()
                .map_err(|_| BotError::user_message("the album id has to be a number"))?;
            let card_uid = parts.next().unwrap_or("").trim();
            cards::add_to_album(&state.db, owner_id, album_id, card_uid).await?;
            modal_embed(
                ctx,
                modal,
                "📚 Added to Album",
                &format!("Placed `{card_uid}` into album `#{album_id}`."),
            )
            .await
        }
        ["m", "album", owner] => {
            let owner_id = owned_id(modal.user.id.get(), owner)?;
            let id = cards::create_album(&state.db, owner_id, &value).await?;
            modal_embed(
                ctx,
                modal,
                "📚 Album Created",
                &format!(
                    "Album `#{id}` (**{}**) is ready! Add cards from your Card Vault.",
                    value.trim()
                ),
            )
            .await
        }
        ["m", "albumadd", owner, album] => {
            let owner_id = owned_id(modal.user.id.get(), owner)?;
            let album_id: i64 = album.parse().unwrap_or(0);
            cards::add_to_album(&state.db, owner_id, album_id, value.trim()).await?;
            let reply = collection::album_reply(state, owner_id, album_id)
                .await?
                .content(format!("Added `{}` to album #{album_id}.", value.trim()));
            modal
                .create_response(
                    ctx.serenity_context,
                    CreateInteractionResponse::UpdateMessage(reply.into_update()),
                )
                .await?;
            Ok(())
        }
        ["m", "albumrem", owner, album] => {
            let owner_id = owned_id(modal.user.id.get(), owner)?;
            let album_id: i64 = album.parse().unwrap_or(0);
            cards::remove_from_album(&state.db, owner_id, album_id, value.trim()).await?;
            let reply = collection::album_reply(state, owner_id, album_id)
                .await?
                .content(format!(
                    "Removed `{}` from album #{album_id}.",
                    value.trim()
                ));
            modal
                .create_response(
                    ctx.serenity_context,
                    CreateInteractionResponse::UpdateMessage(reply.into_update()),
                )
                .await?;
            Ok(())
        }
        _ => Ok(()),
    };
    if let Err(err) = result {
        modal_ephemeral(ctx, modal, &err).await?;
    }
    Ok(())
}

async fn hub_action(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    owner: &str,
    action: &str,
    arg: &str,
) -> Result<(), BotError> {
    let state = ctx.user_data;
    let owner_id = owned(interaction, owner)?;
    match action {
        "home" => {
            let view = hub::home_view(state, owner_id).await?;
            update_view(ctx, interaction, view).await
        }
        "me" => {
            let view = hub::profile_view(
                state,
                owner_id,
                owner_id,
                Some(&interaction.user.name),
                interaction.user.avatar_url(),
            )
            .await?;
            update_view(ctx, interaction, view).await
        }
        "search" => {
            modal(
                ctx,
                interaction,
                &format!("m:search:{owner_id}"),
                "Search Catalog",
                "Character or Series",
                "Name or 6-char series ID",
                "query",
            )
            .await
        }
        "market" => {
            let page: i64 = arg.parse().unwrap_or(0);
            let reply = economy::market_reply(state, owner_id, page).await?;
            update_view(ctx, interaction, reply).await
        }
        "cards" => {
            let page: i64 = arg.parse().unwrap_or(0);
            let reply = collection::inventory_reply(state, owner_id, page).await?;
            update_view(ctx, interaction, reply).await
        }
        "cup" => cup_board(ctx, interaction, owner_id).await,
        "event" => event_board(ctx, interaction, owner_id).await,
        "quests" => {
            let reply = quests::board_reply(state, owner_id).await?;
            update_view(ctx, interaction, reply).await
        }
        "leaders" => {
            let view = social::leaderboard_view(state, owner_id, arg).await?;
            update_view(ctx, interaction, view).await
        }
        "help" => {
            let cat = if arg == "0" { "collect" } else { arg };
            update_view(ctx, interaction, hub::help_view(owner_id, cat)).await
        }
        "daily" => {
            let view = quests::daily_view(state, owner_id).await?;
            update_view(ctx, interaction, view).await
        }
        "drop" => {
            ephemeral_text(ctx, interaction, "✦ Summoning three cards...").await?;
            let guild_id = interaction
                .guild_id
                .map(|id| snowflake_i64(id.get()))
                .transpose()?;
            match drop::post_to_channel(
                state,
                &ctx.serenity_context.http,
                interaction.channel_id,
                guild_id,
                owner_id,
            )
            .await
            {
                Ok(()) => {
                    let _ = interaction
                        .edit_response(
                            ctx.serenity_context,
                            EditInteractionResponse::new()
                                .content("✦ Drop summoned in this channel!"),
                        )
                        .await;
                }
                Err(err) => {
                    if !err.is_user_facing() {
                        tracing::error!(error = %err, "hub drop failed");
                    }
                    let embed = if err.is_user_facing() {
                        err.user_embed()
                    } else {
                        BotError::user_message("That drop failed. The details are in the bot log.")
                            .user_embed()
                    };
                    let _ = interaction
                        .edit_response(
                            ctx.serenity_context,
                            EditInteractionResponse::new().content("").embed(embed),
                        )
                        .await;
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

async fn grab(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    drop_raw: &str,
    slot_raw: &str,
) -> Result<(), BotError> {
    let state = ctx.user_data;
    // Acknowledge immediately (DEFERRED_UPDATE_MESSAGE) so Discord's 3-second
    // interaction deadline never expires while locking, claiming, or rendering.
    interaction
        .create_response(ctx.serenity_context, CreateInteractionResponse::Acknowledge)
        .await?;
    let drop_id: i64 = drop_raw.parse().unwrap_or(0);
    let slot: i16 = slot_raw.parse().unwrap_or(0);
    let user_id = match snowflake_i64(interaction.user.id.get()) {
        Ok(id) => id,
        Err(err) => return component_followup_err(ctx, interaction, &err).await,
    };
    let local = state.lock_drop(drop_id).await;
    let _guard = local.lock().await;
    let key = format!("nooora:drop:{drop_id}");
    if !state.redis_try_lock(&key, 30).await {
        return component_followup_err(
            ctx,
            interaction,
            &BotError::user_message("someone else is resolving this drop"),
        )
        .await;
    }
    let outcome = claim_and_paint(ctx, interaction, state, drop_id, slot, user_id).await;
    state.redis_unlock(&key).await;
    if let Err(err) = outcome {
        component_followup_err(ctx, interaction, &err).await?;
    }
    Ok(())
}

async fn claim_and_paint(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    state: &AppState,
    drop_id: i64,
    slot: i16,
    user_id: i64,
) -> Result<(), BotError> {
    let claimed = drops::claim_slot(&state.db, drop_id, slot, user_id, &state.config).await?;
    let expires: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT expires_at FROM drops WHERE drop_id = $1")
            .bind(drop_id)
            .fetch_optional(&state.db)
            .await?;
    let expires = expires.unwrap_or_else(db::utc_now);
    let fresh = drops::load_slots(&state.db, drop_id).await?;
    let (content, asset, embed, rows) = drop::rerender(state, drop_id, &fresh, expires).await?;
    interaction
        .edit_response(
            ctx.serenity_context,
            EditInteractionResponse::new()
                .content(content)
                .embed(embed)
                .components(rows)
                .attachments(
                    EditAttachments::new()
                        .add(CreateAttachment::bytes(asset.bytes, asset.filename)),
                ),
        )
        .await?;

    let tier = RarityTier::parse(&claimed.rarity_tier);
    let low_print = if claimed.print_number <= 10 {
        " ✨ **Low Print!**"
    } else {
        ""
    };
    let showcase = ui::embed_colored(
        format!("{} Card Claimed!", ui::rarity_icon(tier)),
        format!(
            "You claimed **{}** from *{}* (`{}`)!\n\n\
             **Rarity:** {}\n\
             **Print:** `#{}`{}\n\
             **Card UID:** `{}`\n\
             -# View & equip cosmetics anytime with `/inspect {}` or `fi {}`",
            claimed.character_name,
            claimed.series_name,
            claimed.series_id,
            ui::rarity_badge(tier),
            claimed.print_number,
            low_print,
            claimed.card_uid,
            claimed.card_uid,
            claimed.card_uid,
        ),
        ui::rarity_color_u32(tier),
    );
    interaction
        .create_followup(
            ctx.serenity_context,
            CreateInteractionResponseFollowup::new()
                .ephemeral(true)
                .embed(showcase),
        )
        .await?;
    Ok(())
}

async fn inspect_selected(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    owner: &str,
) -> Result<(), BotError> {
    let owner_id = owned(interaction, owner)?;
    let ComponentInteractionDataKind::StringSelect { values } = &interaction.data.kind else {
        return Ok(());
    };
    let Some(uid) = values.first() else {
        return Ok(());
    };
    interaction
        .create_response(ctx.serenity_context, CreateInteractionResponse::Acknowledge)
        .await?;
    match collection::inspect_reply(ctx.user_data, owner_id, uid).await {
        Ok(reply) => {
            interaction
                .edit_response(ctx.serenity_context, reply.into_edit())
                .await?;
            Ok(())
        }
        Err(err) => component_followup_err(ctx, interaction, &err).await,
    }
}

async fn cosmetic_selected(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    owner: &str,
    card_uid: &str,
) -> Result<(), BotError> {
    let owner_id = owned(interaction, owner)?;
    let ComponentInteractionDataKind::StringSelect { values } = &interaction.data.kind else {
        return Ok(());
    };
    let Some(cosmetic_id) = values.first() else {
        return Ok(());
    };
    interaction
        .create_response(ctx.serenity_context, CreateInteractionResponse::Acknowledge)
        .await?;
    let outcome: Result<(), BotError> = async {
        let equipped =
            collection::toggle_cosmetic(ctx.user_data, owner_id, card_uid, cosmetic_id).await?;
        let banner = if equipped {
            format!("✨ Equipped `{cosmetic_id}`.")
        } else {
            format!("Unequipped `{cosmetic_id}`.")
        };
        let reply = collection::inspect_reply(ctx.user_data, owner_id, card_uid)
            .await?
            .content(banner);
        interaction
            .edit_response(ctx.serenity_context, reply.into_edit())
            .await?;
        Ok(())
    }
    .await;
    if let Err(err) = outcome {
        component_followup_err(ctx, interaction, &err).await?;
    }
    Ok(())
}

async fn cosmetic_clear(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    owner: &str,
    card_uid: &str,
) -> Result<(), BotError> {
    let owner_id = owned(interaction, owner)?;
    interaction
        .create_response(ctx.serenity_context, CreateInteractionResponse::Acknowledge)
        .await?;
    let outcome: Result<(), BotError> = async {
        collection::clear_cosmetics(ctx.user_data, owner_id, card_uid).await?;
        let reply = collection::inspect_reply(ctx.user_data, owner_id, card_uid)
            .await?
            .content("🧹 Cleared all cosmetics from this card.");
        interaction
            .edit_response(ctx.serenity_context, reply.into_edit())
            .await?;
        Ok(())
    }
    .await;
    if let Err(err) = outcome {
        component_followup_err(ctx, interaction, &err).await?;
    }
    Ok(())
}

async fn search_preview_selected(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    owner: &str,
) -> Result<(), BotError> {
    let owner_id = owned(interaction, owner)?;
    let ComponentInteractionDataKind::StringSelect { values } = &interaction.data.kind else {
        return Ok(());
    };
    let Some(raw_id) = values.first() else {
        return Ok(());
    };
    let template_id: i64 = raw_id.parse().unwrap_or(0);
    interaction
        .create_response(ctx.serenity_context, CreateInteractionResponse::Acknowledge)
        .await?;
    match collection::preview_template_reply(ctx.user_data, owner_id, template_id).await {
        Ok(reply) => {
            interaction
                .edit_response(ctx.serenity_context, reply.into_edit())
                .await?;
            Ok(())
        }
        Err(err) => component_followup_err(ctx, interaction, &err).await,
    }
}

async fn album_selected(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    owner: &str,
) -> Result<(), BotError> {
    let owner_id = owned(interaction, owner)?;
    let ComponentInteractionDataKind::StringSelect { values } = &interaction.data.kind else {
        return Ok(());
    };
    let Some(raw) = values.first() else {
        return Ok(());
    };
    let album_id: i64 = raw.parse().unwrap_or(0);
    let reply = collection::album_reply(ctx.user_data, owner_id, album_id).await?;
    update_view(ctx, interaction, reply).await
}

async fn trade_action(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    trade_id: &str,
    action: &str,
) -> Result<(), BotError> {
    let state = ctx.user_data;
    let user_id = snowflake_i64(interaction.user.id.get())?;
    let user = user_id.to_string();
    let lock = state.lock_trade(trade_id).await;
    let _guard = lock.lock().await;
    match action {
        "add" => {
            econ::assert_open_participant(&state.db, trade_id, user_id).await?;
            modal(
                ctx,
                interaction,
                &format!("m:tadd:{trade_id}:{user}"),
                "Add cards",
                "Card uids",
                "uid1, uid2",
                "cards",
            )
            .await
        }
        "remove" => {
            econ::assert_open_participant(&state.db, trade_id, user_id).await?;
            modal(
                ctx,
                interaction,
                &format!("m:trem:{trade_id}:{user}"),
                "Remove a card",
                "Card uid",
                "uid",
                "card",
            )
            .await
        }
        "gold" => {
            econ::assert_open_participant(&state.db, trade_id, user_id).await?;
            modal(
                ctx,
                interaction,
                &format!("m:tgold:{trade_id}:{user}"),
                "Offer Gold",
                "Amount",
                "0",
                "gold",
            )
            .await
        }
        "lock" => {
            let row = econ::lock_side(&state.db, trade_id, user_id).await?;
            update_embed(
                ctx,
                interaction,
                economy::trade_embed(&row),
                economy::trade_rows(&row),
            )
            .await
        }
        "confirm" => {
            let outcome =
                econ::confirm(&state.db, trade_id, user_id, state.config.trade_gate).await?;
            let row = econ::load_trade(&state.db, trade_id)
                .await?
                .ok_or_else(|| BotError::user_message("trade missing"))?;
            update_embed(
                ctx,
                interaction,
                economy::trade_embed(&row).field("Result", economy::confirm_text(&outcome), false),
                economy::trade_rows(&row),
            )
            .await
        }
        "cancel" => {
            let row = econ::cancel(&state.db, trade_id, user_id).await?;
            update_embed(
                ctx,
                interaction,
                economy::trade_embed(&row),
                economy::trade_rows(&row),
            )
            .await
        }
        _ => Ok(()),
    }
}

async fn quest_action(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    owner: &str,
    action: &str,
    quest_id: Option<&str>,
) -> Result<(), BotError> {
    let state = ctx.user_data;
    let owner_id = owned(interaction, owner)?;
    let text = match action {
        "daily" => quests::claim_daily(state, owner_id).await?,
        "claim" => quests::claim_one(state, owner_id, quest_id.unwrap_or("")).await?,
        _ => return Ok(()),
    };
    let reply = quests::board_reply(state, owner_id).await?.content(text);
    update_view(ctx, interaction, reply).await
}

async fn market_action(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    owner: &str,
    action: &str,
    arg: Option<&str>,
    page: i64,
) -> Result<(), BotError> {
    let state = ctx.user_data;
    let owner_id = owned(interaction, owner)?;
    match action {
        "list" => {
            modal(
                ctx,
                interaction,
                &format!("m:list:{owner_id}"),
                "List a card",
                "Uid and price",
                "Ab12Cd34 250",
                "offer",
            )
            .await
        }
        "listcos" => {
            modal(
                ctx,
                interaction,
                &format!("m:listcos:{owner_id}"),
                "List a cosmetic",
                "Cosmetic id and price",
                "frame_1 120",
                "offer",
            )
            .await
        }
        "buy" => {
            let listing_id: i64 = arg.unwrap_or("0").parse().unwrap_or(0);
            let bought =
                econ::buy_listing(&state.db, owner_id, listing_id, state.config.trade_gate).await?;
            let reply = economy::market_reply(state, owner_id, page)
                .await?
                .content(format!(
                    "✅ Purchased listing `#{}` for **{}** Gold!",
                    bought.listing_id,
                    ui::format_gold(bought.price_gold)
                ));
            update_view(ctx, interaction, reply).await
        }
        "cancel" => {
            let listing_id: i64 = arg.unwrap_or("0").parse().unwrap_or(0);
            let cancelled = econ::cancel_listing(&state.db, owner_id, listing_id).await?;
            let reply = economy::market_reply(state, owner_id, page)
                .await?
                .content(format!("Cancelled listing `#{}`.", cancelled.listing_id));
            update_view(ctx, interaction, reply).await
        }
        _ => Ok(()),
    }
}

async fn admin_action(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    owner: &str,
    action: &str,
) -> Result<(), BotError> {
    owned(interaction, owner)?;
    if !can_manage(interaction) {
        return Err(BotError::user_message(
            "you need Manage Server or Administrator",
        ));
    }
    let guild_id = interaction
        .guild_id
        .map(|id| snowflake_i64(id.get()))
        .transpose()?
        .ok_or_else(|| BotError::user_message("use this in a server"))?;
    match action {
        "series" | "set" => {
            modal(
                ctx,
                interaction,
                &format!("m:series:{guild_id}:{owner}"),
                "Link Server Series",
                "6-character Series ID",
                "086c62",
                "series_id",
            )
            .await
        }
        "show" => {
            let text = admin::describe(ctx.user_data, guild_id).await?;
            update_embed(
                ctx,
                interaction,
                ui::embed("🔗 Linked Server Series", text),
                vec![CreateActionRow::Buttons(vec![
                    button(
                        format!("admin:{owner}:series"),
                        "Link Series",
                        ButtonStyle::Primary,
                    ),
                    button(
                        format!("admin:{owner}:show"),
                        "Refresh Status",
                        ButtonStyle::Secondary,
                    ),
                ])],
            )
            .await
        }
        _ => Ok(()),
    }
}

async fn cup_board(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    owner: i64,
) -> Result<(), BotError> {
    let view = social::cup_view(ctx.user_data, owner).await?;
    update_view(ctx, interaction, view).await
}

async fn cup_leave(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    owner: &str,
) -> Result<(), BotError> {
    let owner_id = owned(interaction, owner)?;
    {
        let mut queue = ctx.user_data.cup.lock().await;
        social::prune_cup_queue(&mut queue);
        queue.retain(|ticket| ticket.user_id != owner_id);
    }
    cup_board(ctx, interaction, owner_id).await
}

async fn cup_join(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    owner: &str,
) -> Result<(), BotError> {
    let state = ctx.user_data;
    let owner_id = owned(interaction, owner)?;
    let name = interaction.user.name.clone();
    let mut queue = state.cup.lock().await;
    social::prune_cup_queue(&mut queue);
    if queue.iter().any(|ticket| ticket.user_id == owner_id) {
        return ephemeral_text(ctx, interaction, "You are already in the Nooora Cup queue.").await;
    }
    queue.push_back(CupTicket {
        user_id: owner_id,
        channel_id: interaction.channel_id.get(),
        name,
        queued_at: Instant::now(),
    });
    if queue.len() < 2 {
        drop(queue);
        return cup_board(ctx, interaction, owner_id).await;
    }
    let Some(first) = queue.pop_front() else {
        return Ok(());
    };
    let Some(second) = queue.pop_front() else {
        queue.push_front(first);
        return Ok(());
    };
    drop(queue);
    tracing::info!(
        channel_a = first.channel_id,
        channel_b = second.channel_id,
        "{} vs {}",
        first.name,
        second.name
    );
    let result = cup::play_match(&state.db, first.user_id, second.user_id).await?;
    let winner_name = if result.winner == first.user_id {
        first.name.as_str()
    } else {
        second.name.as_str()
    };
    let loser_name = if result.loser == first.user_id {
        first.name.as_str()
    } else {
        second.name.as_str()
    };
    let result_embed = ui::embed_colored(
        "⚔️ Nooora Cup • Duel Resolved!",
        format!(
            "🏆 **{}** (<@{}>, Deck Power **{}**) defeated **{}** (<@{}>, Deck Power **{}**)!\n\n\
             **Updated Ratings:** <@{}> **{}** (`+15`)  •  <@{}> **{}**",
            winner_name,
            result.winner,
            result.winner_power,
            loser_name,
            result.loser,
            result.loser_power,
            result.winner,
            result.winner_rating,
            result.loser,
            result.loser_rating
        ),
        0xF5B7_31,
    );
    interaction
        .create_response(
            ctx.serenity_context,
            CreateInteractionResponse::Message(
                CreateInteractionResponseMessage::new().embed(result_embed.clone()),
            ),
        )
        .await?;
    if first.channel_id != second.channel_id {
        if let Err(err) = ChannelId::new(first.channel_id)
            .send_message(
                &ctx.serenity_context.http,
                CreateMessage::new()
                    .content(format!("<@{}>", first.user_id))
                    .embed(result_embed),
            )
            .await
        {
            tracing::warn!(error = %err, channel_id = first.channel_id, "failed to notify first cup player");
        }
    }
    Ok(())
}

async fn event_board(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    owner: i64,
) -> Result<(), BotError> {
    let view = social::event_view(ctx.user_data, owner).await?;
    update_view(ctx, interaction, view).await
}

async fn event_claim(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    owner: &str,
) -> Result<(), BotError> {
    let state = ctx.user_data;
    let owner_id = owned(interaction, owner)?;
    match db::events::claim_event(&state.db, owner_id).await? {
        EventClaimOutcome::Claimed { bonus, balance } => {
            let view = social::event_view(state, owner_id).await?.content(format!(
                "♛ Event tribute claimed! **+{}** Gold • New balance: **{}** Gold.",
                ui::format_gold(bonus as i64),
                ui::format_gold(balance)
            ));
            update_view(ctx, interaction, view).await
        }
        EventClaimOutcome::AlreadyClaimed => {
            ephemeral_text(ctx, interaction, "You already claimed this event's reward.").await
        }
        EventClaimOutcome::NoActiveEvent => {
            ephemeral_text(ctx, interaction, "No seasonal event is live right now.").await
        }
    }
}

fn owned(interaction: &ComponentInteraction, owner: &str) -> Result<i64, BotError> {
    owned_id(interaction.user.id.get(), owner)
}

fn owned_id(actual: u64, owner: &str) -> Result<i64, BotError> {
    let owner_id: i64 = owner.parse().unwrap_or(0);
    if actual as i64 != owner_id {
        return Err(BotError::NotYourMenu);
    }
    Ok(owner_id)
}

fn can_manage(interaction: &ComponentInteraction) -> bool {
    interaction
        .member
        .as_ref()
        .and_then(|member| member.permissions)
        .map(|perms| perms.administrator() || perms.manage_guild())
        .unwrap_or(false)
}

fn can_manage_modal(modal: &ModalInteraction) -> bool {
    modal
        .member
        .as_ref()
        .and_then(|member| member.permissions)
        .map(|perms| perms.administrator() || perms.manage_guild())
        .unwrap_or(false)
}

async fn modal(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    custom_id: &str,
    title: &str,
    label: &str,
    placeholder: &str,
    field: &str,
) -> Result<(), BotError> {
    let input = CreateInputText::new(InputTextStyle::Short, label, field)
        .placeholder(placeholder)
        .required(true)
        .max_length(80);
    interaction
        .create_response(
            ctx.serenity_context,
            CreateInteractionResponse::Modal(
                CreateModal::new(custom_id, title)
                    .components(vec![CreateActionRow::InputText(input)]),
            ),
        )
        .await?;
    Ok(())
}

async fn update_embed(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    embed: poise::serenity_prelude::CreateEmbed,
    components: Vec<CreateActionRow>,
) -> Result<(), BotError> {
    interaction
        .create_response(
            ctx.serenity_context,
            CreateInteractionResponse::UpdateMessage(
                CreateInteractionResponseMessage::new()
                    .content("")
                    .embed(embed)
                    .components(components)
                    .files(std::iter::empty()),
            ),
        )
        .await?;
    Ok(())
}

async fn update_view(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    view: crate::ui::View,
) -> Result<(), BotError> {
    interaction
        .create_response(
            ctx.serenity_context,
            CreateInteractionResponse::UpdateMessage(view.into_update()),
        )
        .await?;
    Ok(())
}

async fn ephemeral(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    err: &BotError,
) -> Result<(), BotError> {
    if !err.is_user_facing() {
        tracing::error!(error = %err, "component handler failed");
    }
    let embed = if err.is_user_facing() {
        err.user_embed()
    } else {
        BotError::user_message("Something broke while handling that.").user_embed()
    };
    if interaction
        .create_response(
            ctx.serenity_context,
            CreateInteractionResponse::Message(
                CreateInteractionResponseMessage::new()
                    .ephemeral(true)
                    .embed(embed.clone()),
            ),
        )
        .await
        .is_err()
    {
        let _ = interaction
            .create_followup(
                ctx.serenity_context,
                CreateInteractionResponseFollowup::new()
                    .ephemeral(true)
                    .embed(embed),
            )
            .await;
    }
    Ok(())
}

async fn component_followup_err(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    err: &BotError,
) -> Result<(), BotError> {
    if !err.is_user_facing() {
        tracing::error!(error = %err, "deferred component handler failed");
    }
    let embed = if err.is_user_facing() {
        err.user_embed()
    } else {
        BotError::user_message("Something broke while handling that.").user_embed()
    };
    interaction
        .create_followup(
            ctx.serenity_context,
            CreateInteractionResponseFollowup::new()
                .ephemeral(true)
                .embed(embed),
        )
        .await?;
    Ok(())
}

async fn modal_followup_err(
    ctx: FrameworkContext<'_, AppState, BotError>,
    modal: &ModalInteraction,
    err: &BotError,
) -> Result<(), BotError> {
    if !err.is_user_facing() {
        tracing::error!(error = %err, "deferred modal handler failed");
    }
    let embed = if err.is_user_facing() {
        err.user_embed()
    } else {
        BotError::user_message("Something broke while handling that.").user_embed()
    };
    modal
        .create_followup(
            ctx.serenity_context,
            CreateInteractionResponseFollowup::new()
                .ephemeral(true)
                .embed(embed),
        )
        .await?;
    Ok(())
}

async fn ephemeral_text(
    ctx: FrameworkContext<'_, AppState, BotError>,
    interaction: &ComponentInteraction,
    text: &str,
) -> Result<(), BotError> {
    interaction
        .create_response(
            ctx.serenity_context,
            CreateInteractionResponse::Message(
                CreateInteractionResponseMessage::new()
                    .ephemeral(true)
                    .content(text),
            ),
        )
        .await?;
    Ok(())
}

async fn modal_ephemeral(
    ctx: FrameworkContext<'_, AppState, BotError>,
    modal: &ModalInteraction,
    err: &BotError,
) -> Result<(), BotError> {
    if !err.is_user_facing() {
        tracing::error!(error = %err, "modal handler failed");
    }
    let embed = if err.is_user_facing() {
        err.user_embed()
    } else {
        BotError::user_message("Something broke while handling that.").user_embed()
    };
    if modal
        .create_response(
            ctx.serenity_context,
            CreateInteractionResponse::Message(
                CreateInteractionResponseMessage::new()
                    .ephemeral(true)
                    .embed(embed.clone()),
            ),
        )
        .await
        .is_err()
    {
        let _ = modal
            .create_followup(
                ctx.serenity_context,
                CreateInteractionResponseFollowup::new()
                    .ephemeral(true)
                    .embed(embed),
            )
            .await;
    }
    Ok(())
}

async fn modal_embed(
    ctx: FrameworkContext<'_, AppState, BotError>,
    modal: &ModalInteraction,
    title: &str,
    body: &str,
) -> Result<(), BotError> {
    modal
        .create_response(
            ctx.serenity_context,
            CreateInteractionResponse::Message(
                CreateInteractionResponseMessage::new().embed(ui::embed(title, body)),
            ),
        )
        .await?;
    Ok(())
}

async fn refresh_trade(
    ctx: FrameworkContext<'_, AppState, BotError>,
    modal: &ModalInteraction,
    row: &econ::TradeRow,
) -> Result<(), BotError> {
    if let Some(message) = &modal.message {
        if let Err(err) = message
            .channel_id
            .edit_message(
                ctx.serenity_context,
                message.id,
                poise::serenity_prelude::EditMessage::new()
                    .embed(economy::trade_embed(row))
                    .components(economy::trade_rows(row)),
            )
            .await
        {
            tracing::warn!(error = %err, trade_id = %row.trade_id, "failed to refresh trade message");
        }
    }
    modal
        .create_response(
            ctx.serenity_context,
            CreateInteractionResponse::Message(
                CreateInteractionResponseMessage::new()
                    .ephemeral(true)
                    .content("Offer updated. Both locks were cleared."),
            ),
        )
        .await?;
    Ok(())
}

fn first_input(modal: &ModalInteraction) -> String {
    for row in &modal.data.components {
        for component in row.components.iter() {
            if let poise::serenity_prelude::ActionRowComponent::InputText(input) = component {
                if let Some(value) = &input.value {
                    return value.clone();
                }
            }
        }
    }
    String::new()
}
