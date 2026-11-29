//! What the services and apps on the TV are for, in words: each one's
//! purpose group, a name and one sentence. Written by hand from what ran on
//! tv-living (T-PTMDEUC, 2026-11-29): unit and app names, descriptions,
//! binaries and process names. The Samsung services whose names say
//! nothing were worked out from their binaries' strings, open files,
//! sockets and package manifests (2026-11-29); the evidence for each is in
//! docs/samsung-services.md, and "probably" marks what is still a
//! reading of that evidence. Anything not here is grouped by kind (an app
//! under Apps, a service under The system).

/// What a program is for. The order is the overview's tie-break.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Home,
    Apps,
    Tv,
    Art,
    Phones,
    Voice,
    Devices,
    Network,
    Tracking,
    Updates,
    Suite,
    System,
}

impl Group {
    pub const ALL: [Group; 12] = [
        Group::Home,
        Group::Apps,
        Group::Tv,
        Group::Art,
        Group::Phones,
        Group::Voice,
        Group::Devices,
        Group::Network,
        Group::Tracking,
        Group::Updates,
        Group::Suite,
        Group::System,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Group::Home => "Home screen & menus",
            Group::Apps => "Apps",
            Group::Tv => "Watching TV",
            Group::Art => "Art mode & screensaver",
            Group::Phones => "Phones, casting & SmartThings",
            Group::Voice => "Voice & Bixby",
            Group::Devices => "Bluetooth, USB & accessories",
            Group::Network => "Network",
            Group::Tracking => "Ads, tracking & reports",
            Group::Updates => "Updates",
            Group::Suite => "TV suite",
            Group::System => "The system itself",
        }
    }

    /// One sentence on what the group is.
    pub fn about(self) -> &'static str {
        match self {
            Group::Home => {
                "Samsung Home, its pages and search, the Settings menu, the keyboard and \
                            the volume bar."
            }
            Group::Apps => "Apps you opened, and the ones Samsung keeps ready in the background.",
            Group::Tv => {
                "Channels, inputs, recordings, HDMI control and the picture and sound \
                          output."
            }
            Group::Art => "Art mode and the screensavers.",
            Group::Phones => "AirPlay, Screen Mirroring, phone remotes and SmartThings.",
            Group::Voice => "The voice button, Bixby and the other voice assistants.",
            Group::Devices => "Bluetooth headphones and speakers, game controllers, USB and NFC.",
            Group::Network => "Wi-Fi, the wired network and finding devices on it.",
            Group::Tracking => "Usage statistics, problem reports and analysis of what you watch.",
            Group::Updates => "Firmware and app updates.",
            Group::Suite => "TV suite's own helpers.",
            Group::System => {
                "What the TV needs to run at all: starting apps, the screen, sound \
                              mixing, security, storage, and Samsung services that do not say \
                              what they are for."
            }
        }
    }

    /// The tv-blockd options that switch off something in this group.
    pub fn tweaks(self) -> &'static [&'static str] {
        match self {
            Group::Home => &["home_preload"],
            Group::Apps => &["app_preload"],
            Group::Tv => &["multiview_preload", "disable_hbbtv"],
            Group::Phones => &["airplay"],
            Group::Voice => &["disable_voice"],
            Group::Tracking => &["telemetry", "disable_acr", "disable_ads"],
            Group::Updates => &["otn_lock"],
            _ => &[],
        }
    }
}

/// A known program: a unit, or an app or package id.
pub struct Known {
    pub key: &'static str,
    pub group: Group,
    pub name: &'static str,
    pub what: &'static str,
}

const fn known(key: &'static str, group: Group, name: &'static str, what: &'static str) -> Known {
    Known {
        key,
        group,
        name,
        what,
    }
}

use Group::*;

pub const KNOWN: &[Known] = &[
    // Home screen & menus.
    known("com.samsung.tv.csfs", Home, "Samsung Home", "The home screen and its app bar."),
    known("com.samsung.tv.home.media", Home, "Home: Media page", "The Media page of Samsung Home, with rows of shows and apps."),
    known("com.samsung.tv.home.sidebar", Home, "Home sidebar", "The menu at the left of Samsung Home."),
    known("org.tizen.menu", Home, "Settings menu", "The TV's Settings."),
    known("org.tizen.function-osd", Home, "On-screen remote", "The virtual remote and quick-function panel on screen."),
    known("org.tizen.volume-app", Home, "Volume bar", "Shows the volume when you change it."),
    known("com.samsung.tv.sboard-app", Home, "On-screen keyboard", "Samsung's keyboard for typing with the remote."),
    known("com.samsung.tv.fuzzy-search-engine", Home, "Search", "Finds apps and shows when you search."),
    // Loads each app's UpdatePreview.dll plugin on a timer (preview-updater.dll).
    known("com.samsung.tv.preview-updater", Home, "Home previews", "Runs apps' preview plugins on a timer, so the rows under their tiles in Samsung Home stay current."),
    known("org.tizen.content-tiles-provider", Home, "Home tiles", "Supplies the tiles that Samsung Home shows."),
    known("com.samsung.tv.waapp-contents-provider", Home, "App tiles", "Supplies content from web apps to Samsung Home."),
    // TileSyncScheduler, AcceleratorDataManager, MvpdRegister in its binary.
    known("ContentServiceManager", Home, "App shortcuts", "Downloads the shortcuts that apps show under their tiles in Samsung Home, and your TV provider's app settings."),
    known("global-notif-service.service", Home, "Notifications", "Shows notifications on screen."),
    known("org.tizen.welcome-mode", Home, "Welcome screen", "Samsung's welcome screen."),
    // A D-Bus service com.uifw.colorpick (averagecolor.cpp) from Samsung's UI
    // framework; which app asks it was not found.
    known("color-pick.service", Home, "Picture colour", "Works out the average colour of the picture, probably so Samsung's menus can match it."),
    // Apps.
    known("org.tizen.browser", Apps, "Internet", "Samsung's web browser."),
    known("com.samsung.tv.cobalt-yt", Apps, "YouTube", "YouTube."),
    known("com.samsung.tv.cobalt", Apps, "YouTube crash reporter", "Catches YouTube crashes."),
    known("org.tizen.netflix-app", Apps, "Netflix", "Netflix."),
    known("org.tizen.primevideo", Apps, "Prime Video", "Prime Video."),
    known("com.samsung.tv.aria-video", Apps, "Apple TV", "Apple TV."),
    known("org.tizen.webappservice.service", Apps, "Web app service", "Runs web apps such as YouTube, Prime Video and Apple TV, and starts some in the background."),
    known("pvod-appfw.pvodservice.service", Apps, "Netflix starter", "Starts Netflix in the background so it opens faster."),
    known("org.tizen.litewebappservice", Apps, "Light web apps", "Runs small web apps in the background."),
    known("org.tizen.litewebappservice.service", Apps, "Light web apps starter", "Starts the light web app service."),
    known("org.tizen.chromium-efl.wrt-service-broker", Apps, "Web app background service", "Runs the background parts of web apps."),
    known("dta-agent.service", Apps, "App copy protection", "Installs the copy protection (DRM) that downloaded apps need."),
    known("com.samsung.tv.lightweight-node-service", Apps, "Node.js service", "Runs small background services for apps (Spotify Connect runs here)."),
    // Unit: "Samsung gaming hub daemon service".
    known("com.samsung.tv.ghdaemon", Apps, "Gaming Hub helper", "Notices which games and game controllers you use, for Gaming Hub's recently played list and game mode."),
    // Watching TV.
    known("org.tizen.tv-viewer", Tv, "TV viewer", "Plays live channels and shows the channel banner."),
    known("tvs_deamon.service", Tv, "TV service", "The core of watching TV: tuner, channels and inputs."),
    known("tvs_lite.service", Tv, "TV service helper", "A smaller helper of the TV service."),
    known("source-service.service", Tv, "Inputs", "Switches between TV, HDMI and the other sources."),
    known("slive-provider-daemon.service", Tv, "Samsung TV Plus", "Samsung's free streaming channels, with their programme guide."),
    // bms-service: BmsCreatePlayer, BmsGetAdMarkerData.
    known("bms.service", Tv, "Samsung TV Plus player", "Plays Samsung TV Plus channels, including their ad breaks."),
    // Nagra + Samsung: /dev/dvb/adapter0/hcas0, CASManager, TVkeyInfo, tvkey-cloud.
    known("nagsam-daemon.service", Tv, "TVkey pay-TV", "Decrypts pay-TV channels from providers that use TVkey (Nagra's card-less pay-TV), via the internet or a TVkey USB stick."),
    // UEI QuickSet: IR codesets, "Online Quickset sniffing", aircon keymaps, /dev/lirc1.
    known("com.samsung.tv.qse-daemon.service", Tv, "Universal remote setup", "Recognises the boxes, soundbars and air conditioners the remote can control and looks up their infrared codes, partly online (UEI QuickSet)."),
    // libbam: BackgroundAppManager, AITParser.
    known("bam.service", Tv, "HbbTV app manager", "Starts and stops the red-button apps that a channel lists in its broadcast."),
    known("org.tizen.hbbtv", Tv, "HbbTV", "Red-button apps that broadcasters send with their channels."),
    known("ug-hbbtv-efl", Tv, "HbbTV display", "Draws the red-button apps."),
    known("org.tizen.hbbtv-service", Tv, "HbbTV messages", "Passes broadcasters' messages to the red-button apps."),
    known("org.tizen.sealayer.service", Tv, "Broadcast data", "Reads extra data sent in the broadcast signal."),
    known("ci-daemon.service", Tv, "CI+ module", "Reads pay-TV cards in the Common Interface slot."),
    known("pvr-service.service", Tv, "Recording", "Records programmes to a USB drive."),
    known("tvtimer-manager.service", Tv, "Timers", "The sleep timer and scheduled programmes."),
    known("hdmicec-service.service", Tv, "Anynet+ (HDMI-CEC)", "Lets the TV and HDMI devices switch each other on and off and share the remote."),
    known("org.tizen.mbr-daemon.service", Tv, "Universal remote", "Controls set-top boxes and soundbars with the TV's remote."),
    known("org.tizen.device-detector-service.service", Tv, "HDMI device detection", "Recognises what is plugged into the HDMI inputs."),
    known("QSysLink.service", Tv, "HDMI problem history", "Records HDMI problems for troubleshooting."),
    known("avocd-launcher.service", Tv, "Picture and sound output", "Controls the video and audio output."),
    known("muse-server.service", Tv, "Media playback", "Plays video and audio for apps."),
    known("com.samsung.tv.aisound-app", Tv, "Adaptive sound", "Adjusts the sound to what is playing."),
    known("org.tizen.AISControlManager.service", Tv, "Sound settings", "Applies the sound settings."),
    known("com.samsung.tv.multiscreen.service", Tv, "Multi View", "Shows two sources side by side."),
    // Art mode & screensaver.
    known("org.tizen.art-app", Art, "Art mode", "Shows art while the TV is in Art or Ambient mode."),
    known("com.samsung.tv.home.art", Art, "Home: Art page", "The Art page of Samsung Home."),
    known("com.samsung.tv.glscreensaver-launcher", Art, "Screensaver", "Starts a screensaver when the TV sits idle."),
    known("com.samsung.tv.spotlight-ss", Art, "Spotlight screensaver", "One of the screensavers."),
    // Phones, casting & SmartThings.
    known("com.samsung.tv.airplay-app-2", Phones, "AirPlay", "Plays what iPhones and Macs send to the TV."),
    known("com.samsung.tv.airplay-service-2.service", Phones, "AirPlay receiver", "Waits on the network for iPhones and Macs."),
    known("org.tizen.ScreenMirroring-app-tv", Phones, "Screen Mirroring", "Shows a phone's or laptop's screen on the TV."),
    known("wfd-manager.service", Phones, "Wi-Fi Direct", "The direct Wi-Fi link that Screen Mirroring uses."),
    known("screen_sharing.service", Phones, "Screen sharing", "Shares screens with Samsung phones."),
    known("dmr_service_app", Phones, "DLNA player", "Plays media that other devices on the network send to the TV."),
    known("allshare-svc.service", Phones, "AllShare", "Shares media with devices on the network (DLNA)."),
    known("remote-server.service", Phones, "Remote control apps", "Lets phone apps control the TV over the network."),
    known("msf-server.service", Phones, "Multiscreen server", "Lets phone apps find and talk to the TV."),
    known("com.samsung.tv.mde-framework", Phones, "Multi Device Experience", "Lets Samsung phones and other devices work with the TV."),
    known("org.tizen.easysetup-daemon", Phones, "Easy setup", "Lets the SmartThings app on a phone find and set up the TV."),
    known("com.samsung.tizen.smartthings-thing", Phones, "SmartThings", "Lets the SmartThings app see and control the TV."),
    known("com.samsung.tv.iot-hub-control", Phones, "SmartThings hub", "Controls SmartThings devices from the TV."),
    known("com.samsung.tv.smartthingsfind-daemon", Phones, "SmartThings Find", "Helps find lost Galaxy phones, watches and tags."),
    known("com.samsung.tv.digitalbutler-daemon", Phones, "Digital Butler", "Finds nearby devices and helps connect them."),
    known("user-presence.service", Phones, "Presence", "Notices whether someone is home, for SmartThings."),
    known("wifi-presence.service", Phones, "Wi-Fi presence", "Notices phones on the Wi-Fi, for SmartThings."),
    // Tizen user awareness (libua-api): BLE and Wi-Fi device detection, motion.
    known("ambient-ua-agent.service", Phones, "Phone presence", "Looks for your registered phones over Bluetooth and Wi-Fi, and for motion, to tell whether someone is home."),
    // Its unit says "Start TV viewer", wrongly: Wi-Fi Direct listen, NFC tap,
    // launches ScreenMirroring-app-tv.
    known("p2p-asm.service", Phones, "Screen Mirroring listener", "Keeps Wi-Fi Direct listening so phones can start mirroring to the TV, also by tapping it."),
    known("p2p-asm-UI", Phones, "Screen Mirroring prompts", "Shows the connecting, allow and deny pop-ups when a phone mirrors to the TV."),
    // D-Bus org.tizen.registerdevice: rdm_request_access, allow/deny list.
    known("register-device.service", Phones, "Allowed devices", "Remembers which phones you allowed or denied, and asks when a new one connects."),
    // TV2MOBILE/MOBILE2TV over a Bluetooth SPP socket; logs the TV's MACs and SSID.
    known("registertv-service.service", Phones, "Phone pairing", "Gives Samsung phones the TV's Bluetooth and Wi-Fi addresses over Bluetooth, so they can connect to it quickly."),
    // lighttpd on :8080 (LAN) and 127.0.0.1:8443; pluginentries.xml routes
    // /ws/apps (DIAL), /ws/apps/HbbTV, /ws/apps/TVkey, /smartthings, /ws/RoomSpk.
    known("org.tizen.webserver.service", Phones, "Local web server", "A web server on port 8080 that phones and other devices use to start apps (DIAL), for HbbTV, SmartThings and Wi-Fi speakers."),
    // Voice & Bixby.
    known("org.tizen.voice-app", Voice, "Voice control", "Handles the remote's microphone button."),
    known("org.tizen.voice-client", Voice, "Voice client", "Passes what you say to the voice assistant."),
    known("com.samsung.tv.vif", Voice, "Voice framework", "Samsung's voice framework that the assistants use."),
    known("org.tizen.multi-assistant-service", Voice, "Assistant choice", "Lets you choose between Bixby and the other assistants."),
    known("com.samsung.tv.bixbycapsuleviewer", Voice, "Bixby answers", "Shows Bixby's answers on screen."),
    known("com.samsung.tv.bixby-prov", Voice, "Bixby setup", "Sets up Bixby."),
    known("com.samsung.tv.farfieldvoice", Voice, "Far-field voice", "Listens for your voice through the TV's own microphone."),
    known("com.samsung.tv.ondevice-voice", Voice, "On-device voice", "Understands simple voice commands without the internet."),
    known("com.samsung.tv.action-planner-service", Voice, "Voice actions", "Turns voice requests into actions on the TV."),
    known("org.tizen.tts-engine-vd-interrupt", Voice, "Text to speech", "Reads text out loud, for Voice Guide."),
    // Unit needs featureconf voice.farfield_passthru_support; Bixby/Alexa soundbar strings.
    known("com.samsung.tv.passthru-service", Voice, "Soundbar microphone", "Passes what you say to a Samsung soundbar's microphone on to Bixby or Alexa on the TV."),
    // Bluetooth, USB & accessories.
    known("bluetooth-frwk-service.service", Devices, "Bluetooth", "The Bluetooth connection itself."),
    known("bt.connectionmanager.service", Devices, "Bluetooth connections", "Connects Bluetooth headphones, speakers and keyboards."),
    known("btapp-service.service", Devices, "Bluetooth app", "Bluetooth pairing and settings."),
    known("bt-settings-external-controller-service.service", Devices, "Bluetooth settings", "Bluetooth settings for other apps."),
    known("bleapp-service.service", Devices, "Bluetooth Low Energy", "Low-energy Bluetooth, used by the remote and SmartThings."),
    known("bluetooth-monitor.service", Devices, "Bluetooth monitor", "Watches the Bluetooth connection."),
    known("speaker-manager.service", Devices, "Speakers", "Chooses between the TV speakers, a soundbar and Bluetooth."),
    known("com.samsung.tv.audio-share.service", Devices, "Audio share", "Plays the TV's sound on a phone."),
    known("gamepad-service.service", Devices, "Game controllers", "Game controllers."),
    known("usb-sound-service.service", Devices, "USB sound", "USB speakers and headsets."),
    known("usb-launcher-service.service", Devices, "USB devices", "Reacts to USB drives and devices being plugged in."),
    known("com.samsung.tv.nfc-daemon.service", Devices, "NFC", "Tapping a phone on the TV or remote."),
    known("wireless-cam-service.service", Devices, "Wireless camera", "Uses a phone as a camera for video calls."),
    // "Mobile-Cam-AI" over msf-server (127.0.0.1:8001).
    known("aifw-msf-service.service", Devices, "Phone camera AI", "Runs AI features on the picture of a phone used as the TV's camera."),
    // Bluetooth SPP socket, soundbar/Q-Symphony connect pop-ups.
    known("registerav-service.service", Devices, "Soundbar pairing", "Pairs Samsung soundbars and rear speakers over Bluetooth and shows their connection pop-ups."),
    // D-Bus org.tizen.tv.ssc: IsSoundBarConnected, symphony, eARC, woofer.
    known("ssc-service.service", Devices, "Soundbar control", "Controls a connected Samsung soundbar: Q-Symphony, eARC, sound modes and the subwoofer."),
    // D-Bus org.tizen.tv.networkspeaker.server; listens on TCP 15500, UDP 15600.
    known("org.tizen.acm-service.service", Devices, "Wi-Fi speakers", "Plays the TV's sound on Samsung Wi-Fi soundbars and speakers, and groups them for surround and multiroom."),
    // Network.
    known("connman.service", Network, "Network connection", "Keeps the TV connected to the network."),
    known("net-config.service", Network, "Network settings", "Applies the network settings."),
    known("vd-net-config.service", Network, "Network settings (Samsung)", "Samsung's part of the network settings."),
    known("wpa_supplicant.service", Network, "Wi-Fi login", "Connects to Wi-Fi networks."),
    known("wsm-service.service", Network, "Wi-Fi state", "Tracks the Wi-Fi state."),
    known("wifi-monitor.service", Network, "Wi-Fi chip monitor", "Watches the Wi-Fi hardware."),
    known("NW-Daemon-service.service", Network, "Network daemon", "Samsung's network helper."),
    known("connman-logger.service", Network, "Network log", "Logs network events."),
    known("mdnsd.service", Network, "Device discovery", "Finds devices on the network and announces the TV."),
    known("sddp.service", Network, "Device discovery (SDDP)", "Announces the TV to other devices on the network."),
    // libawm: rssi, interference, link speed, retry rate; memory/awm/intf_bufering.
    known("awm-service.service", Network, "Wi-Fi quality monitor", "Measures the Wi-Fi signal, interference and speed, probably to tell when video buffers because of it."),
    // Ads, tracking & reports.
    known("org.tizen.tv.sp-kpi.service", Tracking, "Health reports", "Collects hardware faults and early warnings (HDMI, network, picture) for Samsung."),
    known("issue_report_agent.service", Tracking, "Problem reports", "Collects logs and crash dumps and uploads them to Samsung."),
    known("abnormal_user_behavior.service", Tracking, "Unusual use reports", "Records what looks like unusual use, for problem reports."),
    // DLF ("data logging framework"): collectors for app, broadcast, remocon,
    // power, setting, kpi; follows vconf db/menu/system/data-service.
    known("data-service.service", Tracking, "Viewing data hub", "Collects what you watch, which apps you open, remote presses and power and settings events, for Samsung's viewing history and statistics."),
    // SmartDB.db (Channel table with MostWatched), ContextServerDataSender, weather.
    known("com.samsung.tv.context-aware-service.service", Tracking, "Viewing history", "Keeps a history of the channels and apps you watch and when, for recommendations, and sends some of it to Samsung."),
    known("com.samsung.tv.context-aware-agent.service", Tracking, "Viewing history agent", "Learns your volume and picture habits and suggests settings."),
    // Presence/segment modes, RadarFetch, KPILogger; reads the viewing data hub.
    known("com.samsung.tv.activity-inference-service.service", Tracking, "Activity guessing", "Guesses whether someone is watching and what they are doing from the TV's events, and logs it for Samsung's statistics."),
    // Starts sa-ui-detector (contents-ui-detector) and ai-cc-position-service.
    known("screen-analysis-service-manager.service", Tracking, "Screen analysis", "Starts the picture analysers: the menu detector that content recognition uses, and subtitle positioning."),
    // ACRInfoCollector, CheckProgramChangeOfTuner, ContentsInfoLogSender.
    known("com.samsung.tv.cis", Tracking, "Programme recognition", "Works out which programme is on, for content recognition (ACR), and logs it for Samsung."),
    known("com.samsung.tv.cis-api-service-app", Tracking, "Programme recognition API", "Tells other Samsung apps which programme is on."),
    // PromotionTable, BenefitApply, /promotion/v1/content/notificationcheck.
    known("org.tizen.dseal", Tracking, "Promotions", "Fetches Samsung's promotions and bundled offers, such as streaming trials, and shows them as notifications."),
    // HtDumpManager, HtPolicyManager, HtMemoryMonitoring, HtUsbStorage; launches hitcomp.
    known("tvs-ht.service", Tracking, "Diagnostic dumps", "Samsung's diagnostic service: collects dumps of the TV's state when Samsung's server policy asks, for problem reports, and starts the Home log recorder."),
    // Runs `dlogutil ... CSFS DEVICED screend` into /tmp/hitcomp/SSM_Buffer.
    known("com.samsung.hitcomp", Tracking, "Home log recorder", "Keeps a compressed log of Samsung Home, power and screen events for Samsung's problem reports."),
    known("canalysis.service", Tracking, "Analytics", "Samsung's analytics."),
    known("canalysis-service.service", Tracking, "Analytics", "Samsung's analytics."),
    known("adagent-service.service", Tracking, "Ad agent", "Samsung's advertising agent."),
    known("contents-recognition-service.service", Tracking, "Content recognition", "Recognises what you watch (ACR)."),
    known("contents-ui-detector-service.service", Tracking, "On-screen content detection", "Detects what is on screen."),
    known("vision-data-recognition-service.service", Tracking, "Vision data recognition", "Recognises what is on screen."),
    known("mirroring-recognition-manager.service", Tracking, "Mirroring recognition", "Recognises what is mirrored to the TV."),
    known("elt-daemon.service", Tracking, "Event logging", "Logs and sends events to Samsung."),
    known("emergency-log-transmitter.service", Tracking, "Emergency log sender", "Sends logs to Samsung after a failure."),
    known("kpi-logging.service", Tracking, "Usage logging", "Logs usage statistics."),
    known("devicetracker.service", Tracking, "Device tracker", "Reports on the TV and the devices around it."),
    known("faultmgr.service", Tracking, "Fault reports", "Collects crash reports."),
    known("ep-agent.service", Tracking, "EP agent", "Part of Samsung's telemetry."),
    known("pisa-service.service", Tracking, "PISA", "Part of Samsung's telemetry."),
    known("dlog_logger.service", Tracking, "System log collector", "Collects the system log."),
    known("trace_manager.service", Tracking, "Trace manager", "Records traces for Samsung."),
    known("smart_deadlock.service", Tracking, "Hang detector", "Detects and reports hangs."),
    // Updates.
    known("swu-auto-upgrade.service", Updates, "Automatic updates", "Checks for and installs firmware updates."),
    known("fw-update-service.service", Updates, "Firmware update", "Installs firmware updates."),
    known("was-background-update.service", Updates, "App updates", "Updates web apps in the background."),
    // TV suite.
    known("org.tvauth.ui", Suite, "TV suite", "This app."),
    known("tv-auth-popupd.service", Suite, "Prompts and messages", "Shows TV suite's approval prompts and short messages."),
    known("tv-authd.service", Suite, "Privilege broker", "Runs what TV suite needs as root, after you approve it."),
    known("tv-blockd.service", Suite, "Blocker", "Blocks ads, tracking and telemetry, and measures this page."),
    known("tv-patchd.service", Suite, "TizenTube", "Adds ad blocking and SponsorBlock to Samsung's YouTube."),
    known("dropbear.service", Suite, "SSH server", "Lets you log in to the TV over SSH."),
    // The system itself.
    known("other", System, "App launcher and boot", "Starts apps and ran the TV's boot scripts."),
    known("kernel", System, "Linux kernel", "The operating system's own threads."),
    known("ac.service", System, "App manager", "Starts, switches and stops apps."),
    known("app-context-manager.service", System, "App hand-over", "Coordinates apps that hand over to each other."),
    known("app-control-service.service", System, "App control", "Routes requests between apps."),
    known("screend.service", System, "Screen manager", "Manages what is on screen."),
    known("pulseaudio.service", System, "Sound mixer", "Mixes the sound of everything that plays."),
    known("settings-service.service", System, "Settings store", "Stores and applies the TV's settings."),
    known("org.tizen.ssoservice", System, "Samsung account", "Keeps you signed in to your Samsung account."),
    known("com.samsung.tizen.samsung-pass-agent", System, "Samsung Pass", "Fills in saved sign-ins."),
    known("org.tizen.autofilld", System, "Autofill", "Fills in text fields."),
    known("scim.service", System, "Text input", "Typing support for all apps."),
    known("pushd.service", System, "Push messages", "Receives push messages for apps."),
    known("stability-monitor.service", System, "Memory watchdog", "Closes apps and processes when memory or the processor runs short."),
    known("device-policy-manager.service", System, "Device policy", "Enforces Samsung's device rules and reports security events."),
    known("reclaimd.service", System, "Memory reclaimer", "Frees memory early so apps keep running."),
    known("resourced.service", System, "Resource manager", "Shares memory and CPU between apps."),
    known("resource-center.service", System, "Resource center", "Hands out the TV's hardware to apps."),
    known("rscmgr-service.service", System, "Hardware resources", "Hands out the video decoders and tuners."),
    known("media-server.service", System, "Media library", "Lists the photos, music and videos on USB drives."),
    known("content-db-provider.service", System, "Content database", "Stores what the media library found."),
    known("mediacontroller.service", System, "Media controller", "Play and pause for whatever is playing."),
    known("deviced.service", System, "Device manager", "Power, display and hardware events."),
    known("storaged.service", System, "Storage", "Watches the internal storage and USB drives."),
    known("sensord.service", System, "Sensors", "Reads the light and other sensors."),
    known("alarm-server.service", System, "Alarms", "Wakes apps at set times."),
    known("data-provider-master.service", System, "Widget data", "Passes data between apps and widgets."),
    known("esd.service", System, "Event system", "Passes system events to apps."),
    known("eventd.service", System, "On-demand starter", "Starts services when they are needed."),
    known("focus-server.service", System, "Focus", "Tracks which app has the screen and sound."),
    known("central-key-manager.service", System, "Key manager", "Keeps encryption keys safe."),
    known("securestorage.service", System, "Secure storage", "Stores secrets for apps."),
    known("security-tzdaemon.service", System, "TrustZone", "Talks to the chip's secure area."),
    known("secure-clock.service", System, "Secure clock", "A clock that apps can trust, for copy protection."),
    known("license-manager-agent.service", System, "Licences", "Checks app licences."),
    known("sfpmd.service", System, "Security service", "Samsung's security protection."),
    known("ps_agent.service", System, "Privileged helper", "Runs privileged tasks for Samsung apps."),
    known("pkgmgr-info.service", System, "Package manager", "Answers which apps are installed."),
    known("org.tizen.NPUManager.service", System, "AI chip", "Manages the TV's AI chip."),
    known("systemd-user-sessions.service", System, "User session", "The session the apps run in."),
    known("systemd-udevd.service", System, "Device events", "Sets up devices as the kernel finds them."),
    known("zone-manager.service", System, "Zones", "Keeps parts of the system apart."),
    known("sdbd.service", System, "Developer connection", "Samsung's developer connection (SDB)."),
    known("socite-remote.service", System, "Remote debugger", "Samsung's remote debugging service."),
    known("vddebugmenu.service", System, "Debug menu", "Samsung's debug menu."),
    known("org.tizen.tv.factory-service.service", System, "Factory tools", "Used in the factory and the service menu."),
    known("org.tizen.tv.automation-service.service", System, "Factory automation", "Used for automated testing in the factory."),
    known("product-operating.service", System, "Product settings", "Applies settings for this model and country."),
    // libcoreapp-api is loaded by tv-viewer, menu, hbbtv and settings-service.
    known("coreapp-service.service", System, "Core app helper", "Starts and keeps track of Samsung's core apps: the TV viewer, Settings and HbbTV."),
    // Installs PlayReady, Widevine, Verimatrix and Marlin keys at boot.
    known("psa-init.service", System, "DRM keys", "Puts the copy protection keys in place that streaming apps need."),
    // gpms.samsungqbe.com: /gpm/provisioning, /gpm/abtest.
    known("comss", System, "Samsung server settings", "Asks Samsung which servers and settings to use in your country, including A/B test settings."),
    known("sesd.service", System, "Samsung services switch", "Turns Samsung's account services on or off, depending on whether you agreed to their terms."),
    // Root; .scs-agent.db, PluginManagerAction, XMPP notifications, appbinarymanager.
    known("scs-agent.service", System, "Security agent", "Fetches security policies and plugins from Samsung and runs them as root, for the device policy manager."),
    known("aifw-data-manager.service", System, "AI model files", "Puts the AI models that apps and updates bring in place."),
    // Loads tztv-tagpro-kmod.ko; KeyCombination, processes.txt, USB path, temperature.
    known("org.tizen.tv.tagpro-service-tv.service", System, "Service recorder", "Records process and temperature history, and saves it to a USB stick when a service engineer asks."),
];

/// A known program by unit, app or package id.
pub fn lookup(key: &str) -> Option<&'static Known> {
    KNOWN.iter().find(|known| known.key == key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_unique_and_written_out() {
        let mut keys: Vec<&str> = KNOWN.iter().map(|known| known.key).collect();
        keys.sort_unstable();
        let count = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), count, "a key twice");
        for known in KNOWN {
            assert!(
                !known.name.is_empty() && known.what.ends_with('.'),
                "{}",
                known.key
            );
        }
        assert_eq!(
            lookup("com.samsung.tv.csfs").map(|known| known.group),
            Some(Group::Home)
        );
        assert!(lookup("made-up.service").is_none());
        // Every option a group offers is one tv-blockd has.
        for group in Group::ALL {
            for key in group.tweaks() {
                assert!(
                    [
                        "app_preload",
                        "home_preload",
                        "multiview_preload",
                        "disable_hbbtv",
                        "airplay",
                        "telemetry",
                        "disable_acr",
                        "disable_ads",
                        "disable_voice",
                        "otn_lock"
                    ]
                    .contains(key),
                    "{key}"
                );
            }
        }
    }
}
