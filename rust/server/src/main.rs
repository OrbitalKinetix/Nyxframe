//! Nyxframe (Rust): the gallery's JSON API, media byte serving (files,
//! thumbnails, previews, HLS), uploads and background jobs.
#![recursion_limit = "512"]

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod agecheck;
mod passkeys;
mod ai;
mod app;
mod auth;
mod autotag;
mod broadcast;
mod cleanup;
mod community;
mod external_comments;
mod endcards;
mod config;
mod db;
mod discord;
mod dl;
mod downloader;
mod extras;
mod http;
mod jobs;
mod localai;
mod media;
mod media_files;
mod metastrip;
mod upgrades;
mod websub;
mod upload_more;
mod mp4sync;
mod music;
mod pages;
mod playlists;
mod ramcache;
mod jsruntime;
mod ytdlp;
mod replace;
mod squeeze;
mod gpu;
mod ratelimit;
mod channel;
mod guard;
mod routes;
mod sync;
mod talk;
mod nocturne;
mod serve;
mod sniff;
mod source_thumb;
mod storage;
mod telemetry;
mod tidy;
mod totp;
mod upload;
mod user_settings;
mod uplink;
mod util;
mod video;
mod tv;
mod watch;
mod webpush;
mod ytcaptions;

use axum::Router;
use axum::routing::{delete, get, patch, post};
use routes::{account as acc, admin as adm, ai_routes as air, browse as brw, collections as col, diag, feeds, media_actions as ma, messages as msg, notify as ntf, projects, site, social as soc};
use std::net::SocketAddr;

fn api_routes() -> Router<app::AppRef> {
    Router::new()
        .route("/api/health", get(acc::health))
        .route("/api/live/checks", get(acc::live_checks))
        .route("/api/status", get(acc::public_status))
        .route("/api/auth/register", post(acc::register))
        .route("/api/auth/login", post(acc::login))
        .route("/api/auth/app-code", post(passkeys::app_code))
        .route("/api/auth/app-handoff", post(passkeys::app_handoff))
        .route("/api/passkeys", get(passkeys::list))
        .route("/api/passkeys/register/start", post(passkeys::register_start))
        .route("/api/passkeys/register/finish", post(passkeys::register_finish))
        .route("/api/passkeys/{id}/delete", post(passkeys::delete))
        .route("/api/passkeys/login/start", post(passkeys::login_start))
        .route("/api/passkeys/login/finish", post(passkeys::login_finish))
        .route("/api/auth/2fa/verify", post(acc::verify_2fa))
        .route("/api/auth/logout", post(acc::logout))
        .route("/api/auth/logout-everywhere", post(sync::sessions::sign_out_everywhere))
        .route("/api/auth/accounts", get(sync::accounts::list))
        .route("/api/auth/accounts/add", post(sync::accounts::add))
        .route("/api/auth/accounts/switch", post(sync::accounts::switch))
        .route("/api/auth/accounts/forget", post(sync::accounts::forget))
        .route("/api/me/sessions", get(sync::sessions::list))
        .route("/api/me/sessions/revoke-others", post(sync::sessions::sign_out_others))
        .route("/api/me/sessions/{session_id}/revoke", post(sync::sessions::revoke_one))
        .route("/api/me/sync", get(sync::hub::poll))
        .route("/api/me/sync/events", get(sync::hub::events))
        .route("/api/me/handoff", get(sync::handoff::take).post(sync::handoff::send))
        .route("/api/me/downloads", get(sync::devices::list).put(sync::devices::report))
        .route("/api/me/downloads/remove", post(sync::devices::remove))
        .route("/api/me/subscriptions/parse", post(sync::subs::read))
        .route("/api/me/channel", get(channel::get_mine).put(channel::put_mine))
        .route("/api/me/channel/verify", post(channel::verify::verify))
        .route("/api/me/channel/unverify", post(channel::verify::unverify))
        .route("/api/users/{username}/channel", get(channel::public))
        .route("/api/me/social", get(talk::prefs::get_mine).put(talk::prefs::put_mine))
        .route("/api/comments/{comment_id}/heart", post(talk::comments::heart))
        .route("/api/comments/{comment_id}/pin", post(talk::comments::pin))
        .route("/api/comments/{comment_id}/approve", post(talk::comments::approve))
        .route("/api/me/held-comments", get(talk::comments::held))
        .route("/api/media/{media_id}/repost", post(talk::reposts::repost).delete(talk::reposts::unrepost))
        .route("/api/me/close-friends", get(talk::circle::list).post(talk::circle::set))
        .route("/api/me/friends-watching", get(talk::circle::friends_watching))
        .route("/api/me/party-invite", post(talk::circle::party_invite))
        .route("/api/collections/{collection_id}/members", get(talk::collab::members).post(talk::collab::invite))
        .route("/api/collections/{collection_id}/members/{user_id}", delete(talk::collab::remove))
        .route("/api/collections/{collection_id}/join", post(talk::collab::join))
        .route("/api/me/shared-collections", get(talk::collab::shared_with_me))
        .route("/api/messages/react/{message_id}", post(talk::dm::react))
        .route("/api/messages/card", get(talk::dm::card))
        .route("/api/community", post(talk::posts::create))
        .route("/api/community/{post_id}", delete(talk::posts::remove))
        .route("/api/community/{post_id}/vote", post(talk::posts::vote))
        .route("/api/users/{username}/community", get(talk::posts::list))
        .route("/api/look-templates", get(channel::templates::list))
        .route("/api/look-templates/{template_id}/apply", post(channel::templates::apply))
        .route("/api/me/look-templates", post(channel::templates::save))
        .route("/api/me/look-templates/{template_id}", delete(channel::templates::remove))
        .route("/api/users/{username}/search", get(channel::search))
        .route("/users/{username}/card.png", get(channel::card::png))
        .route("/api/auth/device/start", post(tv::device_start))
        .route("/api/auth/device/poll", post(tv::device_poll))
        .route("/api/auth/device/approve", post(tv::device_approve))
        .route("/api/tv/home", get(tv::home))
        .route("/api/tv/atlas", get(tv::atlas))
        .route("/api/me/unread", get(tv::unread))
        .route("/link", get(tv::link_get).post(tv::link_post))
        .route("/api/me", get(acc::me))
        .route("/api/me/profile", patch(acc::update_profile))
        .route("/api/me/settings", patch(acc::update_settings))
        .route("/api/me/avatar", post(acc::update_avatar))
        .route("/api/me/age-verification", post(acc::verify_age))
        .route("/api/me/age-verification/apple", post(acc::verify_age_apple))
        .route("/api/me/password", post(acc::change_password))
        .route("/api/me/export", get(acc::export_account))
        .route("/api/me/discord/verify/status", get(acc::discord_verify_status))
        .route("/api/me/discord/verify/start", post(acc::discord_verify_start))
        .route("/api/me/discord/verify/confirm", post(acc::discord_verify_confirm))
        .route("/api/me/discord/unlink", post(acc::discord_unlink))
        .route("/api/appearance/presets", get(acc::appearance_presets))
        .route("/api/me/2fa/status", get(acc::totp_status))
        .route("/api/me/2fa/enroll", post(acc::totp_enroll))
        .route("/api/me/2fa/confirm", post(acc::totp_confirm))
        .route("/api/me/2fa/disable", post(acc::totp_disable))
        .route("/api/me/api-keys", get(acc::list_api_keys).post(acc::create_api_key))
        .route("/api/me/api-keys/{key_id}", delete(acc::revoke_api_key))
        .route("/api/me/media", get(brw::my_media))
        .route("/api/me/on-this-day", get(brw::on_this_day))
        .route("/api/me/stats", get(brw::creator_stats))
        .route("/api/me/year-recap", get(brw::year_recap))
        .route("/api/me/likes", get(brw::feed_liked))
        .route("/api/me/bookmarks", get(brw::feed_saved))
        .route("/api/feed/following", get(brw::feed_following))
        .route("/api/feed/signal", get(brw::feed_signal))
        .route("/api/feed/for-you", get(brw::feed_for_you))
        .route("/api/categories", get(brw::list_categories).post(brw::create_category))
        .route("/api/leaderboard", get(brw::leaderboard))
        .route("/api/media/trending", get(brw::media_trending))
        .route("/api/media/bulk", post(ma::bulk_edit))
        .route("/api/media/bulk-delete", post(ma::bulk_delete))
        .route("/api/media/random", get(ma::media_random))
        .route("/api/me/continue-watching", get(ma::continue_watching))
        .route("/api/media/{media_id}", get(ma::media_detail).patch(ma::update_media).delete(ma::delete_media))
        .route("/api/media/{media_id}/like", post(ma::like_media))
        .route("/api/media/{media_id}/viewing", post(ma::viewing_heartbeat))
        .route("/api/media/{media_id}/view", post(ma::record_view))
        .route("/api/projects", get(projects::list))
        .route("/altstore.json", get(projects::altstore))
        .route("/api/media/{media_id}/bookmark", post(ma::bookmark_media))
        .route("/api/media/{media_id}/comments", post(ma::add_comment))
        .route("/api/media/{media_id}/react", post(ma::react_to_media))
        .route("/api/media/{media_id}/similar", get(ma::similar_media))
        .route("/api/media/{media_id}/history", get(ma::edit_history))
        .route("/api/media/{media_id}/controls", patch(ma::set_controls))
        .route("/api/media/{media_id}/restore", post(ma::restore_media))
        .route("/api/media/{media_id}/report", post(ma::report_media))
        .route("/api/media/{media_id}/watch-progress", get(ma::watch_progress).post(ma::save_watch_progress))
        .route("/api/me/personal-tags", get(ma::my_personal_tags))
        .route("/api/media/{media_id}/personal-tags", post(ma::add_personal_tag))
        .route("/api/media/{media_id}/personal-tags/{tag}", delete(ma::remove_personal_tag))
        .route("/api/comments/{comment_id}", delete(ma::delete_comment))
        .route("/api/comments/{comment_id}/react", post(ma::react_to_comment))
        .route("/api/me/memories", get(ma::my_memories))
        .route("/api/notifications", get(ntf::list))
        .route("/api/notifications/unread-count", get(ntf::unread_count))
        .route("/api/notifications/read-all", post(ntf::mark_all_read))
        .route("/api/notifications/{notification_id}/read", post(ntf::mark_read))
        .route("/api/push/vapid-public-key", get(ntf::vapid_public_key))
        .route("/api/push/subscribe", post(ntf::subscribe))
        .route("/api/push/unsubscribe", post(ntf::unsubscribe))
        .route("/api/saved-searches", get(ntf::list_saved).post(ntf::create_saved))
        .route("/api/saved-searches/{search_id}", delete(ntf::delete_saved))
        .route("/api/saved-searches/{search_id}/mute", patch(ntf::mute_saved))
        .route("/api/saved-searches/{search_id}/pin", patch(ntf::pin_saved))
        .route("/api/tags", get(site::tag_cloud))
        .route("/api/site/announcement", get(site::announcement))
        .route("/api/site/background", get(site::background))
        .route("/api/messages/threads", get(msg::threads))
        .route("/api/messages/{user_id}", get(msg::direct_messages).post(msg::send_direct))
        .route("/api/threads", get(msg::list_groups).post(msg::create_group))
        .route("/api/threads/{group_id}/messages", get(msg::group_messages).post(msg::send_group))
        .route("/api/playlists", get(playlists::list).post(playlists::create))
        .route("/api/playlists/{playlist_id}", patch(playlists::update).delete(playlists::remove))
        .route("/api/playlists/{playlist_id}/items", get(playlists::items))
        .route("/api/playlists/check-all", post(playlists::check_all))
        .route("/api/playlists/preview", post(playlists::preview))
        .route("/api/websub/youtube/{channel_id}", get(websub::verify).post(websub::notice))
        .route("/api/playlists/{playlist_id}/check", post(playlists::check_now))
        .route("/api/playlists/{playlist_id}/items/{video_id}", post(playlists::item_action))
        .route("/api/collections/suggestions", get(col::suggestions))
        .route("/api/collections", get(col::list).post(col::create))
        .route("/api/collections/{collection_id}", get(col::detail))
        .route("/api/collections/{collection_id}/items", post(col::save_item))
        .route("/api/users/search", get(soc::search_users))
        .route("/api/users/suggested", get(soc::suggested_users))
        .route("/api/users/{username}/profile", get(soc::profile_page))
        .route("/api/users/{username}", get(soc::public_profile))
        .route("/api/users/{user_id}/follow", post(soc::follow))
        .route("/api/users/{user_id}/follow-mute", patch(soc::follow_mute))
        .route("/api/users/{user_id}/friend-request", post(soc::friend_request))
        .route("/api/friends/requests", get(soc::friend_requests))
        .route("/api/friends/requests/{request_id}", post(soc::respond_friend_request))
        .route("/api/me/friends", get(soc::my_friends))
        .route("/api/users/{user_id}/followers", get(soc::followers))
        .route("/api/users/{user_id}/following", get(soc::following))
        .route("/api/users/{user_id}/friends", get(soc::user_friends))
        .route("/api/users/{user_id}/block", post(soc::block))
        .route("/api/me/blocks", get(soc::my_blocks))
        .route("/api/me/media/picker", get(serve::media_picker))
        .route("/api/media/download-batch", post(serve::download_batch))
        .route("/api/media/upload/thumbnail", post(serve::stage_thumbnail))
        .route("/api/media/source-thumbnail", post(serve::source_thumbnail_preview))
        .route("/api/media/{media_id}/thumbnail/source", post(serve::thumbnail_from_source))
        .route("/api/media/{media_id}/thumbnail", post(serve::set_thumbnail).delete(serve::clear_thumbnail))
        .route("/api/media/{media_id}/replace", post(replace::replace_image))
        .route("/api/media/{media_id}/thumb", get(serve::thumb))
        .route("/api/media/{media_id}/thumb.webp", get(serve::thumb))
        .route("/api/media/{media_id}/preview", get(serve::preview))
        .route("/api/media/{media_id}/preview.webp", get(serve::preview))
        .route("/api/media/{media_id}/file", get(serve::file))
        .route("/api/media/{media_id}/download", get(serve::download))
        .route("/api/media/{media_id}/download/options", get(dl::options))
        .route("/api/media/{media_id}/download/audio.m4a", get(dl::audio))
        .route("/api/media/{media_id}/download/extras.zip", get(dl::extras))
        .route("/api/media/{media_id}/download-who", axum::routing::put(dl::set_who))
        .route("/api/me/offline-queue", get(dl::queue_list).post(dl::queue_add))
        .route("/api/me/offline-queue/{media_id}", axum::routing::delete(dl::queue_remove))
        .route("/api/media/{media_id}/hls/master.m3u8", get(serve::hls_master))
        .route("/api/media/{media_id}/hls/audio/playlist.m3u8", get(watch::audio::hls_playlist))
        .route("/api/media/{media_id}/hls/audio/{segment}", get(watch::audio::hls_segment))
        .route("/api/media/{media_id}/hls/{quality}/playlist.m3u8", get(serve::hls_playlist))
        .route("/api/media/{media_id}/hls/{quality}/master.m3u8", get(extras::quality_master))
        .route("/api/media/{media_id}/hls/{quality}/iframes.m3u8", get(serve::hls_iframes))
        .route("/api/media/{media_id}/hls/{quality}/{segment}", get(serve::hls_segment))
        .route("/api/media/{media_id}/playback-extras", get(extras::playback_extras))
        .route("/api/media/{media_id}/sprite.jpg", get(extras::sprite_sheet))
        .route("/api/media/{media_id}/sprite.vtt", get(extras::sprite_vtt))
        .route("/api/media/{media_id}/captions/en.vtt", get(extras::captions))
        .route("/api/media/{media_id}/captions/subs.m3u8", get(extras::captions_playlist))
        .route("/api/users/{user_id}/avatar", get(serve::avatar))
        .route("/api/collections/{collection_id}/download", get(serve::download_collection))
        .route("/api/media", get(brw::list_media).post(upload::upload_media))
        .route("/api/media/analyze", post(upload::analyze_media))
        .route("/api/media/upload/init", post(upload::chunk_init))
        .route("/api/media/upload/chunk", post(upload::chunk_append))
        .route("/api/media/upload/finish", post(upload::chunk_finish))
        .route("/api/media/upload/job/{job_id}", get(upload::job_status))
        .route("/api/media/upload/job/{job_id}/retry", post(upload::retry_job))
        .route("/api/media/upload/jobs", get(upload::my_jobs))
        .route("/api/media/upload/session/{session_id}", get(upload::session_status))
        .route("/api/media/upload/precheck", post(upload::precheck_hash))
        .route("/api/me/upload-quota", get(upload::quota_status))
        .route("/api/upload/drafts", get(upload_more::drafts).post(upload_more::save_draft))
        .route("/api/upload/drafts/{draft_id}", delete(upload_more::delete_draft))
        .route("/api/upload/handoff", post(upload_more::handoff))
        .route("/api/media/{media_id}/presence", post(upload_more::presence))
        .route("/api/media/upload/diagnostics", post(diag::upload_diagnostic))
        .route("/api/search/visual", post(upload::visual_search))
        .route("/api/search/meaning", get(localai::meaning))
        .route("/api/ai/local/status", get(localai::status))
        .route("/api/media/{media_id}/visual-similar", get(upload::visual_search_from_media))
        .route("/api/media/{media_id}/ai/train", post(air::train_media))
        .route("/api/media/{media_id}/diagnostics/load", post(diag::media_load))
        .route("/api/media/{media_id}/diagnostics/playback", post(diag::media_playback))
        .route("/api/ai/vision/status", get(air::vision_status))
        .route("/api/ai/vision/training/export", get(air::export_training))
        .route("/api/ai/vision/training", get(air::list_training))
        .route("/api/projects/{app}/download", get(projects::download))
        .route("/api/community/discord", get(community::api))
        .route("/api/stats", get(adm::stats))
        .route("/api/admin/telemetry", get(adm::telemetry))
        .route("/api/admin/reports", get(adm::list_reports))
        .route("/api/admin/reports/{report_id}/resolve", post(adm::resolve_report))
        .route("/api/admin/users", get(adm::list_users))
        .route("/api/admin/users/{user_id}", get(adm::user_summary))
        .route("/api/admin/users/{user_id}/delete", post(adm::delete_user))
        .route("/api/admin/users/{user_id}/ban", post(adm::ban_user))
        .route("/api/admin/users/{user_id}/unban", post(adm::unban_user))
        .route("/api/admin/users/{user_id}/age-check/clear", post(adm::clear_age_check))
        .route("/api/admin/users/{user_id}/quota", post(adm::set_user_quota))
        .route("/api/admin/audit-log", get(adm::audit_log))
        .route("/api/admin/flagged-media", get(adm::flagged_media))
        .route("/api/admin/flagged-media/{media_id}/resolve", post(adm::resolve_flagged))
        .route("/api/admin/storage", get(adm::storage))
        .route("/api/admin/storage/purge-orphans", post(adm::purge_orphans))
        .route("/api/admin/cleanup", get(adm::cleanup_report))
        .route("/api/admin/cleanup/run", post(adm::cleanup_run))
        .route("/api/admin/quarantine/restore", post(adm::quarantine_restore))
        .route("/api/admin/quarantine/delete", post(adm::quarantine_delete))
        .route("/api/admin/speed", get(adm::speed))
        .route("/api/admin/speed/reset", post(adm::speed_reset))
        .route("/api/admin/incidents", post(adm::create_incident))
        .route("/api/admin/incidents/{incident_id}/resolve", post(adm::resolve_incident))
        .route("/api/admin/tags/{tag}/usage", get(adm::tag_usage))
        .route("/api/admin/tags/rename", post(adm::rename_tag))
        .route("/api/admin/site-settings", patch(adm::update_site_settings))
        .route("/api/admin/youtube", get(ytdlp::admin_status))
        .route("/api/admin/youtube/cookies", post(ytdlp::admin_save_cookies).delete(ytdlp::admin_remove_cookies))
        .route("/api/admin/youtube/cookies/test", post(ytdlp::admin_test_cookies))
        .route("/api/admin/youtube/update", post(ytdlp::admin_update))
        .route("/api/admin/background-music", get(music::admin_list).post(music::admin_upload))
        .route("/api/admin/background-music/reorder", post(music::admin_reorder))
        .route("/api/admin/background-music/air", post(broadcast::admin_air))
        .route("/api/admin/background-music/import", post(music::admin_import))
        .route("/api/admin/background-music/import-playlist", post(music::admin_import))
        .route("/api/admin/background-music/{track_id}", delete(music::admin_delete).patch(music::admin_update))
        .route("/api/admin/background-music/{track_id}/reprocess", post(music::admin_reprocess))
        .route("/api/admin/music-stations/{slug}", patch(music::admin_station))
        .route("/api/background-music", get(music::catalog))
        .route("/api/background-music/listen", post(music::listen))
        .route("/api/background-music/now", get(broadcast::now))
        .route("/api/background-music/{track_id}/file", get(music::file))
        .route("/api/background-music/{track_id}/art", get(music::art))
        .route("/api/background-music/{track_id}/event", post(music::event))
        .route("/api/me/music", get(music::prefs).put(music::prefs))
        .route("/api/me/music/hidden", post(music::hide))
        // Nocturne features (src/nocturne/).
        .route("/api/media/{media_id}/heat", post(nocturne::heat::report))
        .route("/api/media/{media_id}/clip.mp4", get(nocturne::clips::download))
        .route("/api/media/{media_id}/variants", get(nocturne::variants::api))
        .route("/api/media/{media_id}/palette", get(nocturne::palette::api))
        .route("/api/me/look-alikes", get(nocturne::variants::mine))
        // Watching & browsing (watch/: profiles, queue, notes, skips, series...)
        .route("/api/me/profiles", get(watch::profiles::list).post(watch::profiles::create))
        .route("/api/me/profiles/{profile_id}", patch(watch::profiles::update).delete(watch::profiles::remove))
        .route("/api/me/profiles/{profile_id}/switch", post(watch::profiles::switch))
        .route("/api/media/{media_id}/hide", post(watch::hide::hide_post))
        .route("/api/me/muted-tags", post(watch::hide::mute_tag))
        .route("/api/me/muted-creators", post(watch::hide::mute_creator))
        .route("/api/me/hidden", get(watch::hide::list))
        .route("/api/me/progress", get(watch::progress::batch))
        .route("/api/media/{media_id}/mine", get(watch::mine))
        .route("/api/media/{media_id}/watched", post(watch::progress::mark))
        .route("/api/me/queue", get(watch::queue::list).post(watch::queue::add))
        .route("/api/me/queue/reorder", post(watch::queue::reorder))
        .route("/api/me/queue/clear", post(watch::queue::clear))
        .route("/api/me/queue/{media_id}", delete(watch::queue::remove))
        .route("/api/media/{media_id}/notes", get(watch::notes::list).post(watch::notes::add))
        .route("/api/notes/{note_id}", patch(watch::notes::update).delete(watch::notes::remove))
        .route("/api/me/notes", get(watch::notes::mine))
        .route("/api/me/creator-prefs/{creator_id}", post(watch::prefs::save))
        .route("/api/series/{series_id}", get(watch::series::api).patch(watch::series::rename))
        .route("/api/media/{media_id}/series", get(watch::series::of_media))
        .route("/api/media/{media_id}/chapters", get(watch::chapters::get).put(watch::chapters::edit))
        .route("/api/media/{media_id}/transcript", get(watch::transcript::get))
        .route("/api/media/{media_id}/captions/translate", post(watch::transcript::request))
        .route("/api/media/{media_id}/captions/translated.vtt", get(watch::transcript::vtt))
        .route("/api/premieres", get(watch::premieres::list))
        .route("/api/media/{media_id}/premiere", get(watch::premieres::state).post(watch::premieres::schedule))
        .route("/api/media/{media_id}/premiere/remind", post(watch::premieres::remind))
        .route("/api/channels", get(watch::channels::api_list))
        .route("/api/channels/{slug}", get(watch::channels::api_now))
        .route("/api/search/suggest", get(watch::search::suggest))
        .route("/api/parties", post(nocturne::party::create))
        .route("/api/parties/{code}", get(nocturne::party::get).delete(nocturne::party::end))
        .route("/api/parties/{code}/events", get(nocturne::party::events))
        .route("/api/parties/{code}/state", post(nocturne::party::set_state))
        .route("/api/parties/{code}/chat", post(nocturne::party::chat))
        .route("/api/parties/{code}/settings", post(nocturne::party::settings))
        .route("/api/night-gallery", get(nocturne::gallery::deck))
        .route("/api/constellation", get(nocturne::constellation::api))
        .route("/oembed", get(nocturne::embed::oembed))
        .route("/embed/{media_id}", get(nocturne::embed::page))
        .route("/party/{code}", get(nocturne::party::page))
        .route("/night-gallery", get(nocturne::gallery::page))
        .route("/constellation", get(nocturne::constellation::page))
        .route("/studio/look-alikes", get(nocturne::variants::page))
        .route("/feed.xml", get(feeds::site))
        .route("/feed/me.xml", get(feeds::personal))
        .route("/feed/category/{file}", get(feeds::category))
        .route("/feed/user/{file}", get(feeds::user))
        .route("/feed/tag/{file}", get(feeds::tag))
        .route("/sitemap.xml", get(feeds::sitemap))
        .route("/", get(pages::home_c))
        .route("/media/{media_id}", get(pages::watch))
        .route("/media/{media_id}/download", get(dl::page::page))
        .route("/media/{media_id}/image", get(pages::media_image))
        .route("/browse", get(pages::browse_c))
        .route("/category/{category_id}", get(pages::category_c))
        .route("/search", get(pages::search_c))
        .route("/trending", get(pages::trending_c))
        .route("/users/{username}", get(pages::profile_c))
        .route("/library", get(pages::library))
        .route("/library/notes", get(watch::pages::notes_page))
        .route("/settings/hidden", get(watch::pages::hidden_page))
        .route("/profiles", get(watch::pages::profiles_page))
        .route("/series/{series_id}", get(watch::pages::series_page))
        .route("/channels", get(watch::pages::channels_page))
        .route("/channels/{slug}", get(watch::pages::channel_page))
        .route("/login", get(pages::login))
        .route("/app-auth", get(pages::app_auth))
        .route("/upload", get(pages::upload))
        .route("/upload/playlists", get(pages::upload_playlists))
        .route("/upload/phone", get(pages::upload_phone))
        .route("/downloader", get(downloader::page))
        .route("/api/downloader/probe", post(downloader::probe))
        .route("/api/downloader/download", post(downloader::start))
        .route("/api/downloader/jobs", get(downloader::list))
        .route("/api/downloader/jobs/{job_id}", axum::routing::delete(downloader::remove))
        .route("/api/downloader/jobs/{job_id}/file", get(downloader::file))
        .route("/api/downloader/jobs/{job_id}/post", post(downloader::save_as_post))
        .route("/site/a/{name}", get(pages::assets::serve))
        .route("/site/site.css", get(pages::assets::serve))
        .route("/following", get(pages::feeds::following))
        .route("/liked", get(pages::feeds::liked))
        .route("/for-you", get(pages::feeds::for_you))
        .route("/media/{media_id}/similar", get(pages::feeds::similar))
        .route("/visual-search", get(pages::feeds::visual_search))
        .route("/users", get(pages::social::users))
        .route("/friends", get(pages::social::friends))
        .route("/notifications", get(pages::social::notifications))
        .route("/messages", get(pages::social::messages))
        .route("/collections", get(pages::social::collections))
        .route("/collections/{collection_id}", get(pages::social::collection))
        .route("/studio", get(pages::studio::studio))
        .route("/settings", get(pages::settings::settings))
        .route("/admin", get(pages::admin::admin))
        .route("/status", get(pages::info::status))
        .route("/api-docs", get(pages::info::api_docs))
        .route("/other-projects", get(pages::info::other_projects))
        .route("/year-recap", get(pages::info::year_recap))
        .route("/profile", get(pages::info::my_profile))
        .route("/favicon.ico", get(pages::assets::serve))
        .route("/favicon.svg", get(pages::assets::serve))
        .route("/apple-touch-icon.png", get(pages::assets::serve))
        .route("/pwa-192.png", get(pages::assets::serve))
        .route("/pwa-512.png", get(pages::assets::serve))
        .route("/manifest.webmanifest", get(pages::info::static_file))
        .route("/service-worker.js", get(pages::info::static_file))
        .route("/site/img/{name}", get(pages::info::static_file))
}

/// Anything unmatched: JSON 404 for the API, the site's 404 page otherwise.
async fn fallback(req: http::Req) -> http::R<http::Reply> {
    if req.method != axum::http::Method::GET || req.path.starts_with("/api/") {
        return Err(http::Reply::err(404, "Not found"));
    }
    // Short channel links: /@name -> /users/name.
    if let Some(to) = channel::short_link(&http::url_decode(&req.path)) {
        return Ok(http::Reply::redirect(&to).status(301));
    }
    pages::not_found(&req).await
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    // `nyxframe gpu-exec -- <ffmpeg argv>`: the relay to the GPU worker
    // (gpu.rs). Tiny and synchronous: no runtime, no settings, no database.
    if args.get(1).map(String::as_str) == Some("gpu-exec") {
        let argv: Vec<String> = args.iter().skip(2).skip_while(|a| *a == "--").cloned().collect();
        std::process::exit(gpu::exec_main(argv));
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    // `nyxframe gpu-worker`: the container that owns the GPU (gpu.rs).
    if args.get(1).map(String::as_str) == Some("gpu-worker") {
        return rt.block_on(gpu::worker_main());
    }
    rt.block_on(serve_main())
}

async fn serve_main() -> anyhow::Result<()> {
    let settings = config::Settings::load();
    let addr: SocketAddr = format!("{}:{}", settings.host, settings.port).parse()?;
    let app = app::App::new(settings);
    pages::assets::warm();
    localai::init();
    // Fast-disk tier: new originals land here and are read from here first.
    storage::init(&app.settings.uploads_dir, &app.settings.extra_roots);
    storage::init_large(app.settings.large_file_bytes as u64, &app.settings.large_file_root);
    if !app.settings.hot_dir.is_empty() {
        let _ = std::fs::create_dir_all(format!("{}/staging", app.settings.hot_dir));
        media_files::set_hot_root(Some(app.settings.hot_dir.clone()));
    }
    // `nyxframe cleanup [--dry-run]`: one storage-doctor pass, report on stdout.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("cleanup") {
        let dry = args.iter().any(|a| a == "--dry-run" || a == "-n");
        match cleanup::run(&app, dry).await {
            Some(r) => println!("{}", serde_json::to_string_pretty(&r)?),
            None => eprintln!("a cleanup pass is already running"),
        }
        return Ok(());
    }
    upgrades::ensure(&app).await;
    sync::start(&app).await;
    channel::start(&app).await;
    talk::start(&app).await;
    dl::start(&app).await;
    upload::configure(&app).await;
    let parties = nocturne::party::restore(&format!("{}/_parties.json", app.settings.uploads_dir));
    if parties > 0 {
        println!("[nyxframe] watch parties: restored {parties} room(s)");
    }
    community::start(&app);
    if std::env::var("GALLERY_DISABLE_JOBS").is_err() {
        jobs::start(&app);
    }
    gpu::start(&app);
    match app.db.one("SELECT now()::text AS now", &[]).await {
        Ok(Some(r)) => println!("[nyxframe] Postgres reachable (server time: {})", r["now"].as_str().unwrap_or("?")),
        other => println!("[nyxframe] WARNING: Postgres not reachable at startup: {:?}", other.err()),
    }
    {
        let app = app.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            pages::warm_public(app).await;
        });
    }
    let router = api_routes()
        .route_layer(axum::middleware::from_fn(http::tag_pattern))
        .fallback(fallback)
        .layer(axum::middleware::from_fn_with_state(app.clone(), http::middleware))
        .with_state(app.clone());
    let listener = tokio::net::TcpListener::bind(addr).await?;
    println!("[nyxframe] listening on {addr}");
    axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async {
            let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal");
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
        })
        .await?;
    // Rooms survive the restart (see nocturne::party).
    nocturne::party::save_now();
    Ok(())
}
