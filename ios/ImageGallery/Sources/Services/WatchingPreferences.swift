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
    static var profileId: Int64 {
        get { Int64(UserDefaults.standard.integer(forKey: "watch_profile_id")) }
        set { UserDefaults.standard.set(Int(newValue), forKey: "watch_profile_id") }
    }
}
