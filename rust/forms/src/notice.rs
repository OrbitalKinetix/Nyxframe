//! What a notification says: one wording for the server (web push and the
//! notifications page), the website and the apps (through the core).

/// `(title, sentence)` for a notification of `kind`.
///
/// - `actor`: who did it (display name, else username); "Someone" when unknown.
/// - `media_title`: the post it's about, when there is one.
/// - `preview`: the notification's own text (system notices carry their whole message here).
///
/// A kind this version doesn't know shows its preview, else a plain line: never a
/// made-up action.
pub fn notice(kind: &str, actor: Option<&str>, media_title: Option<&str>, preview: Option<&str>) -> (String, String) {
    let a = actor.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("Someone");
    let title = media_title.map(str::trim).filter(|s| !s.is_empty());
    let preview = preview.map(str::trim).filter(|s| !s.is_empty());
    let (t, b) = match kind {
        "follow" => ("New follower", format!("{a} followed you.")),
        "friend_request" => ("Friend request", format!("{a} sent you a friend request.")),
        "friend_accept" => ("Friend request accepted", format!("{a} accepted your friend request.")),
        "comment" => ("New comment", format!("{a} commented{}.", title.map(|t| format!(" on \"{t}\"")).unwrap_or_else(|| " on your post".into()))),
        "message" => ("New message", format!("{a} sent you a message.")),
        "mention" => ("You were mentioned", format!("{a} mentioned you in a comment.")),
        "repost" => ("Your post was reposted", format!("{a} reposted your post.")),
        "community" => ("New community post", format!("{a} posted in their community.")),
        "party_invite" => ("Watch party", format!("{a} invited you to a watch party.")),
        "collection_invite" => ("Shared collection", format!("{a} invited you to a shared collection.")),
        "report_outcome" => ("About your report", "We looked at a post you reported.".to_string()),
        "digest" => ("Your Nyxframe day", preview.unwrap_or("You have new notifications.").to_string()),
        "reply" => ("New reply", format!("{a} replied to your comment.")),
        "like" => ("New like", format!("{a} liked your post.")),
        "reaction" => ("New reaction", format!("{a} reacted to your post.")),
        "comment_reaction" => ("New reaction", format!("{a} reacted to your comment.")),
        "new_upload" | "upload" => ("New upload", format!("{a} uploaded{}.", title.map(|t| format!(" \"{t}\"")).unwrap_or_else(|| " something new".into()))),
        "premiere" => ("Premiere starting", format!("{} is premiering now. Watch it together.", title.map(|t| format!("\"{t}\"")).unwrap_or_else(|| "A video".into()))),
        "playlist_import" => ("Playlist import", preview.unwrap_or("Your playlist import has news.").to_string()),
        "new_sign_in" => ("New sign-in", preview.unwrap_or("Your account was signed in on a new device.").to_string()),
        "upload_ready" => ("Your upload is ready", preview.unwrap_or("Your upload finished processing.").to_string()),
        "saved_search" => ("Saved search match", preview.unwrap_or("A new post matches one of your saved searches.").to_string()),
        _ => ("Nyxframe", preview.map(str::to_string).unwrap_or_else(|| "You have a new notification.".into())),
    };
    (t.to_string(), b)
}

#[cfg(test)]
mod tests {
    use super::notice;

    #[test]
    fn says_who_and_what() {
        assert_eq!(notice("follow", Some("Vox"), None, None).1, "Vox followed you.");
        assert_eq!(notice("comment", Some("Vox"), Some("Night shift"), None).1, "Vox commented on \"Night shift\".");
        assert_eq!(notice("comment", None, None, None).1, "Someone commented on your post.");
        assert_eq!(notice("follow", Some("  "), None, None).1, "Someone followed you.");
    }

    #[test]
    fn system_notices_use_their_own_text() {
        assert_eq!(notice("new_sign_in", None, None, None).1, "Your account was signed in on a new device.");
        assert_eq!(notice("new_sign_in", None, None, Some("Signed in on Apple TV")).1, "Signed in on Apple TV");
        assert_eq!(notice("upload_ready", None, None, Some("")).1, "Your upload finished processing.");
    }

    #[test]
    fn unknown_kinds_never_invent_an_action() {
        assert_eq!(notice("brand_new_kind", Some("Vox"), None, None).1, "You have a new notification.");
        assert_eq!(notice("brand_new_kind", None, None, Some("Read me")).1, "Read me");
        assert!(!notice("brand_new_kind", Some("Vox"), None, None).1.contains("did something"));
    }
}
