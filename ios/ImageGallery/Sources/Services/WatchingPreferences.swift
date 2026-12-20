import Foundation

/// The viewer's watching switches (iPhone, iPad and Apple TV). Stored only;
/// every decision they feed is made by the Rust core's `WatchSession`.
enum WatchingPreferences {
    private static func flag(_ key: String, _ fallback: Bool) -> Bool {
        UserDefaults.standard.object(forKey: key) == nil ? fallback : UserDefaults.standard.bool(forKey: key)
    }

    /// SponsorBlock sponsor segments are skipped by themselves (with Undo).
    static var skipSponsors: Bool {
        get { flag("watch_skip_sponsors", true) }
        set { UserDefaults.standard.set(newValue, forKey: "watch_skip_sponsors") }
    }

    /// Through silences at 2.5x.
    static var smartSpeed: Bool {
        get { flag("watch_smart_speed", false) }
        set { UserDefaults.standard.set(newValue, forKey: "watch_smart_speed") }
    }

    /// Apple TV: the post's comments drift across the video, see-through.
    static var commentShower: Bool {
        get { flag("watch_comment_shower", true) }
        set { UserDefaults.standard.set(newValue, forKey: "watch_comment_shower") }
    }

    /// Loud videos are turned down to the same level as the rest.
    static var evenVolume: Bool {
        get { flag("watch_even_volume", true) }
        set { UserDefaults.standard.set(newValue, forKey: "watch_even_volume") }
    }

    /// The next episode starts when the credits do.
    static var binge: Bool {
        get { flag("watch_binge", true) }
        set { UserDefaults.standard.set(newValue, forKey: "watch_binge") }
    }

    /// On cellular, start at 360p.
    static var dataSaver: Bool {
        get { flag("watch_data_saver", false) }
        set { UserDefaults.standard.set(newValue, forKey: "watch_data_saver") }
    }

    /// The viewer profile this device uses (0 = the account's main one).
    /// On Apple TV it is remembered per Apple TV user when tvOS tells the app
    /// who is using it (needs the user-management entitlement; without it
    /// there is one choice for the whole box, as before).
    static var profileId: Int64 {
        get { Int64(UserDefaults.standard.integer(forKey: profileKey)) }
        set { UserDefaults.standard.set(Int(newValue), forKey: profileKey) }
    }

    private static var profileKey: String {
        #if os(tvOS)
        if let user = appleTVUser { return "watch_profile_id.\(user)" }
        #endif
        return "watch_profile_id"
    }

    #if os(tvOS)
    /// TVUserManager().currentUserIdentifier, looked up dynamically so a build
    /// or tvOS version without it simply has none.
    private static var appleTVUser: String? {
        guard let cls = NSClassFromString("TVUserManager") as? NSObject.Type else { return nil }
        let manager = cls.init()
        let sel = NSSelectorFromString("currentUserIdentifier")
        guard manager.responds(to: sel) else { return nil }
        return (manager.perform(sel)?.takeUnretainedValue() as? String).flatMap { $0.isEmpty ? nil : $0 }
    }
    #endif
}
