# What Samsung's unexplained services do

The System tab in the manager explains each program from
`bins/tv-auth-ui/src/programs.rs`. These Samsung services and background
apps had names that said nothing and no public documentation. This is what
they turned out to be, worked out read-only on tv-living (T-PTMDEUC, firmware
of 2026-02-24) on 2026-11-29.

**How.** Unit files (`systemctl show -p FragmentPath`), `strings` of each
binary (D-Bus names, log messages, source file paths from Samsung's build,
URLs), open files and sockets (`/proc/PID/fd` against `/proc/net/{unix,tcp,udp}`),
package manifests (`/usr/share/packages/*.xml`) and the package database
(`/opt/dbspace/.pkgmgr_parser.db`). Samsung's services log to `/dev/null` and
dlog is empty here, so logs could not help. Nothing on the TV was changed.

**"Safe to stop"** below is a reading of what each one does, not a test:
nothing was stopped. Most units have `Restart=always`, so stopping one only
lasts if it is masked (tv-blockd's runtime masks) or its app disabled.

## Ads and tracking

### data-service (`data-service.service`) — viewing data hub
- **What:** Samsung's "data logging framework" (DLF). It loads collectors
  from `/usr/bin/data-service-collector/` (`app`, `broadcast`, `kpi`,
  `network`, `policy`, `power`, `remocon`, `sensor`, `setting`, `source`,
  `system`, `time`). Their manifests list what they publish: the current app,
  programme and channel changes (also "Changed/ACR"), Samsung TV Plus events,
  remote presses, power on/off reasons, and about 20 KPI streams
  (`20_appexec`, `20_tvplus`, `20_remocon`, `20_context_aware`, …).
- **Evidence:** D-Bus names `org.tizen.tv.logger`, `org.tizen.tv.dataservice`;
  links curl and reads `/opt/data/cert/vdca.pem`. The context-aware and
  activity-inference services require it. It runs as `owner` with
  `/dev/micom-msg`, the sound and the picture devices open.
- **Setting:** vconf `db/menu/system/data-service` (20 = on, 19 = off; Vetro
  turned it off) is probably the menu switch for it; not checked in the binary.
- **Tracking:** yes, it is the source of Samsung's viewing data.
- **Stop?** Probably safe: what reads it is the viewing history, activity
  guessing and statistics. Stopping it also stops context-aware-service,
  which `Requires=` it.

### context-aware-service and -agent — viewing history
- **Evidence:** `SmartDB.db` with a `Channel` table (start and end time,
  channel, `MostWatched`, service provider); `ContextServerDataSender`,
  `ContextServerPolicy`, `ServerPolicy.json`, a weather client,
  `CxAppsRecommend`; sends DUID, country and model.
- **What:** keeps a history of the channels and apps you watch and when, for
  recommendations, and sends some of it to Samsung's context server.
- **Tracking:** yes. **Stop?** Probably safe; Samsung Home's recommendations
  may get worse. Already listed as a candidate in rust-tv-suite-plan.md.

### activity-inference-service — activity guessing
- **Evidence:** `ActivitySegment`, `PresenceMode`, `SegmentMode`,
  `RadarFetch`, `DLFDataCollector`, `KPILogger`, `frame_tv`.
- **What:** guesses whether someone is watching and what they are doing from
  the data hub's events (and a radar sensor on models that have one), and
  logs it as KPI. The old catalog sentence was right.
- **Tracking:** yes. **Stop?** Probably safe.

### screen-analysis-service-manager — screen analysis
- **Evidence:** starts `/usr/bin/sa-ui-detector` and
  `/usr/bin/ai-cc-position-service`; its config
  (`screen-analysis-dbmgr/shared/sasm_config/sasm.config`) has
  `UiContentsDetectorEvent` and `AICCPositionEvent`.
- **What:** a starter for the picture analysers: the on-screen menu detector
  (`contents-ui-detector-service`, which tv-blockd's telemetry option already
  masks) and AI subtitle positioning.
- **Tracking:** indirectly. **Stop?** Probably safe; subtitles stop moving
  out of the way of on-screen text.

### CIS (`com.samsung.tv.cis`, unit `com.samsung.tv.cis-service-app`) — programme recognition
- **Evidence:** "contents information service": `ACRInfoCollector`,
  `CheckProgramChangeOfTuner` (its process name), `ContentsInfoLogSender`,
  `ContentsInfoUnifiedLogger`, `ACR_EVENT_DISCLAIMER_AGREEMENT`.
- **What:** works out which programme is on, as part of ACR, and logs it.
- **Tracking:** yes (ACR). **Stop?** Probably safe. It is a service app that
  amd restarts, so it would need `pkgcmd -D` like tv-blockd's
  `disable_acr`; worth adding to that option.

### cis-api-service-app — programme recognition API
- **Evidence:** "contents information api service app", D-Bus
  `/samsung/tizen/CisApi`, `ACR_EVENT_PROGRAM_CHANGED`.
- **What:** tells other Samsung apps which programme is on.
- **Tracking:** part of it. **Stop?** Together with CIS.

### dseal (`org.tizen.dseal`) — promotions
- **Evidence:** `PromotionTable`, `BenefitPackage`, `UseGuide`,
  `BenefitApply`, `GetBenefitStatus`, `/promotion/v1/content/notificationcheck/`,
  `/promotion/v1/content/targetcheck/`, deep links into apps, "Display login
  popup". Its unit says "Listening and parsing RCT table in the stream", but
  the binary is about promotions; it also reads TV Plus (Freesia) and
  InfoLink data.
- **What:** fetches Samsung's promotions and bundled offers (such as
  streaming-service trials that come with the TV) and shows them as
  notifications. Its database is empty on tv-living.
- **Ads:** yes. **Stop?** Safe; you lose the offers.

### hitcomp (`com.samsung.hitcomp`) — Home log recorder
- **Evidence:** runs `dlogutil -r 1024 -n 1 -f /tmp/hitcomp/SSM_Buffer ...
  CSFS:I DEVICED:I screend:I` as its child; `CLogCompressor`, template
  databases in `/opt/usr/share/HitComp/Default` (`CSFS_*.db`, `DEVICED_*.db`,
  `screend_*.db`), "Dump uploading pending from HT".
- **What:** keeps a compressed ring buffer of Samsung Home, power and screen
  log lines, dumped for Samsung's problem reports.
- **Tracking:** problem reports. **Stop?** Safe. On tv-living dlog is empty,
  so it records nothing anyway.

### bms (`bms.service`) — Samsung TV Plus player
- **Evidence:** `bms-service` in the TV Plus package; `BmsCreatePlayer`,
  `BmsGetAdMarkerData`, `BmsGetPlaybackData`, `STvPlus/`.
- **What:** plays Samsung TV Plus channels, including their ad breaks.
- **Ads:** carries TV Plus ads. **Stop?** TV Plus stops playing.

`slive-provider-daemon` is confirmed as Samsung TV Plus (`TVPlusWebApp`,
`FCTVPlusAPI`, Freesia guide database `freesia_ontv_0.db`).

## Watching TV

### nagsam-daemon — TVkey pay-TV
- **Evidence:** "NagSam" = Nagra + Samsung. Runs as root from sysinit with
  `/dev/dvb/adapter0/hcas0`, `tzdev` (TrustZone) and `eeprom` open; libraries
  in `/opt/usr/apps/org.tizen.nagsam/lib` (`CASManager`, `CloudPipeline`,
  `TVkeyInfo`, `OperatorProfile`, `tvkey-cloud`, `tvkey-apps://`).
  `op/tvkey_list_downloaded.json` is empty here.
- **What:** TVkey, Nagra's card-less pay-TV: decrypts channels of providers
  that use it, from the cloud or a TVkey USB stick, instead of a CI+ card.
- **Stop?** Safe unless your TV provider uses TVkey. Root, sysinit.

### qse-daemon (`com.samsung.tv.qse-daemon`) — universal remote setup
- **Evidence:** UEI QuickSet strings (`QuickSetRetrieveCodeSet`,
  `UEI_ir_module_blast_pattern`, "Online Quickset sniffing Result", aircon
  keymaps), `/dev/lirc1`, a 7.5 MB binary with curl.
- **What:** recognises connected boxes, soundbars and air conditioners and
  looks up the infrared codes the remote needs, partly online.
- **Stop?** Safe if you do not control other devices with the Samsung
  remote; it may send device information to UEI's service.

### bam (`bam.service`) — HbbTV app manager
- **Evidence:** `libbam` "BackgroundAppManager" with an `AITParser`
  (Application Information Table), D-Bus `/org/samsung/bam`.
- **What:** starts and stops the red-button apps a channel lists in its
  broadcast. Belongs with HbbTV.
- **Stop?** Safe if HbbTV is off (`disable_hbbtv`).

## Phones and casting

### p2p-asm — Screen Mirroring listener
- **Evidence:** its unit says "Start TV viewer", which is wrong (copied from
  another unit). The binary keeps Wi-Fi Direct listening ("ASM mode"),
  handles NFC tap and BLE wake, and launches `ScreenMirroring-app-tv`.
  `docs/samsung-qn90b-architecture.md` repeated the wrong name; fixed.
- **Stop?** Screen Mirroring from phones stops working.

### p2p-asm-UI — Screen Mirroring prompts
- The connecting, allow and deny pop-ups p2p-asm starts.

### register-device — allowed devices
- **Evidence:** D-Bus `org.tizen.registerdevice` (`rdm_request_access`,
  `rdm_get_list`, …): a list of devices by name, Bluetooth, Wi-Fi and P2P
  MAC, with allow/deny status.
- **What:** remembers which phones you allowed or denied, and asks when a
  new one connects. **Stop?** Not advised: mirroring and phone remotes use it.

### registertv — phone pairing
- **Evidence:** TV2MOBILE / MOBILE2TV over a Bluetooth SPP socket; prints the
  TV's Bluetooth, Wi-Fi, Ethernet and P2P MACs and SSID.
- **What:** gives Samsung phones the TV's addresses over Bluetooth so they
  can connect quickly. **Stop?** Probably safe; phones take longer to find the TV.

### ambient-ua-agent — phone presence
- **Evidence:** Tizen "user awareness" (`libua-api`): adds users and their
  phones, BLE/Wi-Fi detection, motion sensor, "Absence Detected"; D-Bus
  `net.auad`, runs as `network_fw`.
- **What:** notices whether your registered phones are nearby, for
  SmartThings presence and Ambient mode. **Stop?** Probably safe.

### org.tizen.webserver — local web server
- **Evidence:** lighttpd + FastCGI, listening on **port 8080 on all
  interfaces** and 127.0.0.1:8443. `conf/*/pluginentries.xml` routes
  `/ws/apps` (DIAL), `/ws/apps/HbbTV`, `/ws/apps/TVkey`, `/smartthings`,
  `/ws/eden`, `/ws/RoomSpk/lsp/livestream`, `/SCSA`, `/ws/route`.
- **What:** lets phones and other devices on your network start apps
  (DIAL, e.g. casting to YouTube), HbbTV companion screens, SmartThings, and
  Wi-Fi speaker streams. **Stop?** Casting by DIAL and those features stop.
  It is open to the LAN.

## Voice

### passthru-service — soundbar microphone
- **Evidence:** unit only starts with
  `voice.farfield_passthru_support`; `BixbyWakeupSetting`, Alexa/Bixby,
  "SBAR ... BUILTIN_MIC" strings; wanted by `aov-service` (always-on voice).
- **What:** passes voice from a Samsung soundbar's built-in microphone to
  Bixby or Alexa on the TV. **Stop?** Safe without such a soundbar.

## Sound and accessories

### registerav — soundbar pairing
- Bluetooth SPP socket, soundbar/Q-Symphony connect pop-ups, theme images
  for surround speakers. Pairs Samsung soundbars and rear speakers.

### ssc-service — soundbar control
- D-Bus `org.tizen.tv.ssc` (`IsSoundBarConnected`, Q-Symphony, eARC, sound
  modes, woofer). Needed if a Samsung soundbar is connected.

### acm-service — Wi-Fi speakers
- D-Bus `org.tizen.tv.networkspeaker.server`; listens on TCP 15500 and UDP
  15600; `CMultiroomMgr`, surround groups, Wi-Fi soundbars. Plays the TV's
  sound on Samsung Wi-Fi speakers. Safe to stop without them.

### aifw-msf-service — phone camera AI
- "Remote AI MSF Service": "Mobile-Cam-AI", connects to the Multiscreen
  server at 127.0.0.1:8001. AI features on a phone used as the TV's camera.
  Safe to stop if you never use a phone as camera.

## Network

### awm-service (`/usr/sbin/awm-app`) — Wi-Fi quality monitor
- D-Bus `fi.w1.awm_app` (the wpa_supplicant namespace); `awm_get_rssi`,
  interference, link speed, retry rate, traffic; vconf
  `memory/awm/intf_bufering`, `intf_lowres`. Probably tells the system when
  video buffers or drops in quality because of the Wi-Fi. Probably safe to stop.

## System

### coreapp-service — core app helper
- `libcoreapp-api` is loaded by `tv-viewer`, `menu`, `hbbtv_app` and
  `settings-service`; the service hands them process IDs. Do not stop.

### psa-init — DRM keys
- Installs PlayReady, Widevine, Verimatrix, Marlin and AppDRM keys from
  secure storage at boot. Do not stop: streaming apps need the keys.

### comss — Samsung server settings
- Asks `gpms.samsungqbe.com` (Samsung's "GPM") for the country's server
  list, service domains, config properties and **A/B test** settings
  (`/gpm/abtest/v1/`). `sesd`, SSO and the web app service read its results.
  Not advised to stop; Samsung's online services may not find their servers.

### sesd — Samsung services switch
- "Samsung Experience Service" daemon: enables or disables SES agents
  (`ses_disagreement`, `ses_disabled`) and handles Smart Hub resets. Probably
  safe, but untested.

### SCSAgent (`scs-agent.service`) — security agent
- Root, from `device-policy-manager`; `PluginManagerAction`,
  `ScheduleManagerAction`, XMPP notification client, `appbinarymanager`,
  "No update version in Server". Fetches security policies and plugins from
  Samsung and runs them. A remote channel into root; stopping it is probably
  harmless to features but untested.

### aifw-data-manager — AI model files
- Moves AI model files from apps and updates into `/opt/usr/data/aifw`. Keep.

### tagpro (`org.tizen.tv.tagpro-service-tv`) — service recorder
- Loads `tztv-tagpro-kmod.ko`; records process events and temperatures, and
  on a key combination writes `processes.txt` and history to a USB stick.
  Stays on the TV. Safe to stop.

### color-pick — picture colour
- D-Bus `com.uifw.colorpick` from Samsung's UI framework
  (`video-color-pick/averagecolor.cpp`): the average colour of the video.
  Which app asks it was not found (a filesystem-wide search was too slow);
  probably for menu backgrounds. Probably safe to stop.

### Gaming Hub helper (`com.samsung.tv.ghdaemon`)
- Unit "Samsung gaming hub daemon service": `TizenGameMonitor`, gamepads,
  recently played games, game sessions. Safe to stop without Gaming Hub.

## Corrections to older guesses

- "Context awareness" → viewing history; it stores and sends what you watch.
- "Activity guessing", "Screen analysis", "Samsung TV Plus"
  (`slive-provider-daemon`): confirmed.
- "Home previews": runs apps' preview plugins (`UpdatePreview.dll`) on a
  timer; only on models with enough memory (`preview-updater.sh`).
- "Content service" (`ContentServiceManager`): downloads the shortcuts
  ("accelerators") apps show under their tiles and the TV provider (MVPD)
  config, rather than suggestions.
