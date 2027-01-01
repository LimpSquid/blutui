use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::{Arc, Mutex};

use anyhow::Context;
use futures::StreamExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::time::timeout;

static TEST_IMAGE: &[u8] = include_bytes!("test.png");

#[derive(Debug, Clone)]
struct Slave {
    ip: IpAddr,
    port: u16,
    name: String,
    model: String,
}

#[derive(Clone)]
struct State {
    volume: i32,
    mute: bool,
    etag: u64,
    state: String,
    title: String,
    service: String,
    secs: u64,
    node_name: String,
    settings: HashMap<String, String>,
    playlist: Vec<String>,
    track: usize,
    slaves: Vec<Slave>,
}

impl Default for State {
    fn default() -> Self {
        let playlist = vec![
            "Mock Track One".to_string(),
            "Mock Track Two".to_string(),
            "Mock Track Three".to_string(),
        ];

        Self {
            volume: 10,
            mute: false,
            etag: 0,
            state: "stream".to_string(),
            title: playlist[0].clone(),
            service: "Spotify".to_string(),
            secs: 3,
            node_name: String::new(),
            settings: HashMap::new(),
            playlist,
            track: 0,
            slaves: Vec::new(),
        }
    }
}

#[derive(Clone)]
pub struct Device {
    pub model: String,
    pub version: String,
    pub mac: String,
    pub ip: IpAddr,
    pub api_port: u16,
    pub web_port: u16,

    state: Arc<Mutex<State>>,
    etag_watch: watch::Sender<u64>,
}

impl Device {
    pub fn new(
        name: String,
        model: String,
        version: String,
        mac: String,
        ip: IpAddr,
        api_port: u16,
        web_port: u16,
    ) -> Self {
        let (etag_watch, _) = watch::channel(0);
        let state = State {
            node_name: name,
            ..Default::default()
        };

        Self {
            model,
            version,
            mac,
            ip,
            api_port,
            web_port,
            state: Arc::new(Mutex::new(state)),
            etag_watch,
        }
    }

    pub async fn run(self) -> anyhow::Result<()> {
        let listeners = vec![bind(self.api_port).await?, bind(self.web_port).await?];
        let mut accepts = futures::stream::SelectAll::new();
        for listener in listeners {
            accepts.push(
                futures::stream::unfold(listener, |listener| async move {
                    let (result, listener) = match listener.accept().await {
                        Ok((stream, _peer)) => (Ok(stream), listener),
                        Err(err) => (Err(err), listener),
                    };
                    Some((result, listener))
                })
                .boxed(),
            );
        }

        while let Some(result) = accepts.next().await {
            tokio::spawn(handle_stream(self.clone(), result?));
        }

        Ok(())
    }

    fn current_etag(&self) -> u64 {
        *self.etag_watch.borrow()
    }

    fn snapshot(&self) -> State {
        self.state.lock().expect("poisoned lock").clone()
    }

    fn mutate(&self, f: impl FnOnce(&mut State)) {
        let mut inner = self.state.lock().expect("poisoned lock");
        f(&mut inner);
        inner.etag += 1;
        let etag = inner.etag;
        drop(inner);
        self.etag_watch.send(etag).ok();
    }

    fn log_changes(&self, before: &State) {
        let after = self.snapshot();
        let mut changed = Vec::new();
        if after.volume != before.volume {
            changed.push(format!("volume {} -> {}", before.volume, after.volume));
        }
        if after.mute != before.mute {
            changed.push(format!("mute {} -> {}", before.mute, after.mute));
        }
        if after.state != before.state {
            changed.push(format!("state {:?} -> {:?}", before.state, after.state));
        }
        if after.title != before.title {
            changed.push(format!("title {:?} -> {:?}", before.title, after.title));
        }
        if after.service != before.service {
            changed.push(format!(
                "service {:?} -> {:?}",
                before.service, after.service
            ));
        }
        if after.track != before.track {
            changed.push(format!("track {} -> {}", before.track, after.track));
        }
        if after.node_name != before.node_name {
            changed.push(format!(
                "node_name {:?} -> {:?}",
                before.node_name, after.node_name
            ));
        }
        if after.etag != before.etag {
            changed.push(format!("etag {} -> {}", before.etag, after.etag));
        }
        if after.settings != before.settings {
            after
                .settings
                .iter()
                .filter_map(|(name, after)| {
                    let before = before.settings.get(name);
                    if before.is_none_or(|before| before != after) {
                        Some((name, before, after))
                    } else {
                        None
                    }
                })
                .for_each(|(name, before, after)| {
                    if let Some(before) = before {
                        changed.push(format!("setting '{name}' {before} -> {after}"))
                    } else {
                        changed.push(format!("setting '{name}' -> {after}"))
                    }
                });
        }
        if changed.is_empty() {
            return;
        }

        tracing::info!(changes = %changed.join(", "), "state changed");
    }

    fn sv(&self, id: &str, default: &str) -> String {
        self.snapshot()
            .settings
            .get(id)
            .cloned()
            .unwrap_or_else(|| default.to_string())
    }

    fn db(&self) -> i32 {
        -62 + self.snapshot().volume
    }

    pub fn set_volume_level(&self, level: i32) {
        let level = level.clamp(0, 100);
        self.mutate(|b| b.volume = level);
    }

    pub fn step_volume(&self, db: f64) {
        let current = self.snapshot().volume;
        self.set_volume_level(current + db.round() as i32);
    }

    pub fn set_mute(&self, mute: bool) {
        self.mutate(|b| b.mute = mute);
    }

    fn apply_setting(&self, key: &str, value: &str) {
        match key {
            "nodename" | "zonename" => self.mutate(|b| b.node_name = value.to_string()),
            _ => {
                let key = key.to_string();
                let value = value.to_string();
                self.mutate(|b| {
                    b.settings.insert(key, value);
                });
            }
        }
    }

    pub fn play(&self, url: Option<&str>) {
        self.mutate(|b| match url {
            Some(url) if !url.is_empty() => {
                b.title = url.to_string();
                b.state = "play".to_string();
                b.service = "Radio".to_string();
            }
            _ => b.state = "play".to_string(),
        });
    }

    pub fn pause(&self) {
        self.mutate(|b| b.state = "pause".to_string());
    }

    pub fn stop(&self) {
        self.mutate(|b| b.state = "stop".to_string());
    }

    fn step_track(&self, delta: isize) {
        self.mutate(|b| {
            let len = b.playlist.len();
            b.track = (b.track as isize + delta).rem_euclid(len as isize) as usize;
            b.title = b.playlist[b.track].clone();
            b.state = "play".to_string();
        });
    }

    pub fn load_preset(&self, id: usize) {
        self.mutate(|b| {
            b.title = format!("Preset {id}");
            b.state = "play".to_string();
            b.service = "Preset".to_string();
        });
    }

    pub fn add_slaves(&self, ips: &[IpAddr], ports: &[u16]) {
        self.mutate(|b| {
            for (i, ip) in ips.iter().enumerate() {
                let port = ports.get(i).copied().unwrap_or(self.api_port);
                b.slaves.push(Slave {
                    ip: *ip,
                    port,
                    name: format!("Mock Slave {}", i + 1),
                    model: "Pulse Flex 2i".to_string(),
                });
            }
        });
    }

    pub fn remove_slaves(&self, ips: &[IpAddr], ports: &[u16]) {
        self.mutate(|b| {
            b.slaves.retain(|s| {
                !ips.iter()
                    .zip(ports.iter())
                    .any(|(ip, p)| *ip == s.ip && *p == s.port)
            });
        });
    }
}

impl Device {
    fn status_xml(&self) -> String {
        let i = self.snapshot();
        format!(
            r#"
<status etag="{etag}">
  <actions><action name="back"/></actions>
  <canSeek>0</canSeek>
  <currentImage>/images/capture/test.png</currentImage>
  <cursor>0</cursor>
  <db>{db}</db>
  <image>/images/capture/test.png</image>
  <indexing>0</indexing>
  <inputId>input2</inputId>
  <inputTypeIndex>arc-1</inputTypeIndex>
  <mid>5</mid>
  <mode>1</mode>
  <mute>{mute}</mute>
  <pid>24</pid>
  <prid>0</prid>
  <repeat>2</repeat>
  <secs>{secs}</secs>
  <service>{service}</service>
  <serviceType>AudioInputs</serviceType>
  <settingsGroupId>capture-input2</settingsGroupId>
  <shuffle>0</shuffle>
  <sid>38</sid>
  <sleep/>
  <song>0</song>
  <state>{state}</state>
  <stationImage>/images/capture/ic_tvNP.png</stationImage>
  <syncStat>{sync_stat}</syncStat>
  <title1>{title}</title1>
  <twoline_title1>{title2}</twoline_title1>
  <volume>{volume}</volume>
</status>"#,
            etag = i.etag,
            db = self.db(),
            mute = i.mute as u8,
            secs = i.secs,
            service = i.service,
            state = i.state,
            sync_stat = i.etag,
            title = i.title,
            title2 = i.title,
            volume = i.volume,
        )
    }

    fn sync_status_xml(&self) -> String {
        let i = self.snapshot();
        let id = format!("{}:{}", self.ip, self.api_port);
        let mut slaves = String::new();
        for slave in &i.slaves {
            slaves.push_str(&format!(
                r#"<slave id="{}" port="{}" name="{}" model="{}"/>"#,
                slave.ip, slave.port, slave.name, slave.model
            ));
        }
        format!(
            r#"
<SyncStatus etag="{etag}" syncStat="{sync_stat}" version="{version}" id="{id}" db="{db}" volume="{volume}" name="{name}" model="{model}" modelName="PULSE CINEMA" class="soundbar" distance="2.5" icon="/images/players/{model_icon}_nt.png" brand="Bluesound" schemaVersion="36" mac="{mac}" initialized="true">
  <zoneOptions>
    <option zoneMaster="true">front</option>
  </zoneOptions>
  <pairWithSub/>
  <bluetoothOutput/>
  <audioPresetUrl url="/audioPreset"/>
  {slaves}
</SyncStatus>"#,
            etag = i.etag,
            sync_stat = i.etag,
            version = self.version,
            id = id,
            db = self.db(),
            volume = i.volume,
            name = i.node_name,
            model = self.model,
            model_icon = self.model,
            mac = self.mac,
            slaves = slaves,
        )
    }

    fn volume_xml(&self) -> String {
        let i = self.snapshot();
        format!(
            r#"<volume db="{}" offsetDb="0" mute="{}" source="" etag="{}">{}</volume>"#,
            self.db(),
            i.mute as u8,
            i.etag,
            i.volume,
        )
    }

    fn input_selection_xml(&self) -> String {
        r#"
<radioBrowse>
  <item text="HDMI ARC" URL="Capture:spdif-input?id=input2"/>
  <item text="Analog Input" URL="Capture:analog-input?id=input0"/>
  <item text="Optical Input" URL="Capture:optical-input?id=input1"/>
</radioBrowse>"#
            .to_string()
    }

    fn presets_xml(&self) -> String {
        r#"
<presets>
  <preset id="1" name="Preset 1"/>
  <preset id="2" name="Preset 2"/>
  <preset id="3" name="Preset 3"/>
</presets>"#
            .to_string()
    }

    fn diagnostics_html(&self) -> String {
        format!(
            r#"
<html><body>
  <div class="ui-block-a">Connected to Network:</div><div class="ui-block-b">Mock</div>
  <div class="ui-block-a">Signal strength:</div><div class="ui-block-b">-40dBm</div>
  <div class="ui-block-a">Uptime:</div><div class="ui-block-b">69:42:00</div>
  <div class="ui-block-a">BluOS Version:</div><div class="ui-block-b">{version}</div>
</body></html>"#,
            version = self.version,
        )
    }

    fn settings_xml(&self, id: Option<&str>) -> String {
        match id {
            None => self.settings_root(),
            Some(id) => self
                .settings_menu_group(id)
                .map(|menu| format!(r#"<settings schemaVersion="28">{menu}</settings>"#))
                .unwrap_or_else(|| r#"<settings schemaVersion="28"/>"#.to_string()),
        }
    }

    fn settings_root(&self) -> String {
        format!(
            r#"
<settings schemaVersion="28">
  <setting class="alarms" count="0" displayName="Alarms" enabled="0" icon="/images/settings/ic_alarms.png" id="alarms"/>
  <setting class="sleep" displayName="Sleep timer" icon="/images/settings/ic_sleeptimer.png" id="sleep" sleep=""/>
  {audio}
  {player}
  {library}
</settings>"#,
            audio = self.menu_audio(),
            player = self.menu_player(),
            library = self.menu_library(),
        )
    }

    fn settings_menu_group(&self, id: &str) -> Option<String> {
        let body = match id {
            "audio" => self.menu_audio(),
            "subw" => self.menu_sub(),
            "player" => self.menu_player(),
            "capture" => self.menu_capture(),
            "capture-input0" => self.menu_capture_input(0),
            "capture-input1" => self.menu_capture_input(1),
            "capture-input2" => self.menu_capture_input(2),
            "ir_remote" => self.menu_ir_remote(),
            "bluos_remote" => self.menu_bluos_remote(),
            "proximity" => self.menu_proximity(),
            "library" => self.menu_library(),
            _ => return None,
        };
        Some(body)
    }

    fn eq_range(id: &str, display: &str, value: &str) -> String {
        format!(
            r#"<setting class="range" displayName="{display}" id="{id}" name="{id}" url="/alsa_setting" value="{value}">
  <value min="-6" max="6" step="1" units="dB"/>
</setting>"#,
        )
    }

    fn menu_audio(&self) -> String {
        let preset = self.sv("preset", "movie");
        let replay_gain = self.sv("replayGainMode", "smart");
        let upmix = self.sv("eq-upmix", "ON");
        let virt = self.sv("eq-virt", "ON");
        let vlamp = self.sv("eq-vlamp", "ON");
        let limits = self.sv("volumeLimits", "-65,0");

        format!(
            r#"<menuGroup displayName="Audio" icon="/images/settings/ic_audio.png" id="audio">
  <setting class="list" displayName="Listening Mode" id="preset" name="preset" style="inline" url="/alsa_setting" value="{preset}">
   <value displayName="Off" name="off"/>
   <value displayName="Music" name="music"/>
   <value displayName="Movie" name="movie"/>
   <value displayName="Late Night" name="night"/>
  </setting>
  <setting class="list" displayName="Replay-gain" icon="/images/settings/ic_replaygain.png" id="replayGainMode" name="replayGainMode" url="/audiomodes" value="{replay_gain}">
   <value displayName="Disabled" name="none"/>
   <value displayName="Track gain" name="track"/>
   <value displayName="Album gain" name="album"/>
   <value displayName="Smart gain" name="smart"/>
  </setting>
  {eq_treble}
  {eq_bass}
  {eq_centre}
  <setting class="boolean" displayName="Surround Upmixer" id="eq-upmix" name="eq-upmix" url="/alsa_setting" value="{upmix}"/>
  <setting class="boolean" displayName="Virtualizer" id="eq-virt" name="eq-virt" url="/alsa_setting" value="{virt}"/>
  <setting class="boolean" displayName="Volume Leveler" id="eq-vlamp" name="eq-vlamp" url="/alsa_setting" value="{vlamp}"/>
  <setting class="dual-range" displayName="Volume limits (dB)" id="volumeLimits" name="volumeLimits" url="/audiomodes" value="{limits}">
   <value max="0" min="-90" units="dB"/>
  </setting>
  <setting class="button" displayName="Reset All" id="reset" name="reset" style="center" url="/alsa_setting"/>
  {sub}
</menuGroup>"#,
            eq_treble = Self::eq_range("eq-treble", "Treble", &self.sv("eq-treble", "0")),
            eq_bass = Self::eq_range("eq-bass", "Bass", &self.sv("eq-bass", "1")),
            eq_centre = Self::eq_range(
                "eq-centre-trim",
                "Centre Volume Trim",
                &self.sv("eq-centre-trim", "1")
            ),
            sub = self.menu_sub(),
        )
    }

    fn menu_sub(&self) -> String {
        let subwoofer = self.sv("subwoofer", "default");
        let sub_vol = self.sv("eq-subwoofer_volume", "0");
        let phase = self.sv("eq-phase_invert", "0");
        format!(
            r#"<menuGroup displayName="Subwoofer" icon="/images/settings/icon_subwoofer.png" id="subw" name="subwoofer" url="/audiomodes" value="{subwoofer}">
  <setting class="boolean" displayName="Subwoofer" id="subwoofer" name="subwoofer" url="/audiomodes" value="{subwoofer}">
   <value displayName="Off" name="default"/>
   <value displayName="On" name="withsub"/>
  </setting>
  <setting class="range" displayName="Subwoofer Volume" id="eq-subwoofer_volume" name="eq-subwoofer_volume" url="/alsa_setting" value="{sub_vol}">
   <value max="6" min="-6" step="1" units="dB"/>
   <dependsOn name="subwoofer" value="withsub"/>
  </setting>
  <setting class="list" displayName="Subwoofer Phase" id="eq-phase_invert" name="eq-phase_invert" url="/alsa_setting" value="{phase}">
   <value displayName="0°" name="0"/>
   <value displayName="180°" name="8"/>
   <dependsOn name="subwoofer" value="withsub"/>
  </setting>
</menuGroup>"#
        )
    }

    fn menu_player(&self) -> String {
        let node_name = self.snapshot().node_name.clone();
        let brightness = self.sv("ledbrightness", "off");
        let standby = self.sv("amplifierStandby", "ON");
        let zoneap = self.sv("zoneap-enable", "ON");
        let model = self.model.clone();
        let ip = self.ip;
        format!(
            r#"<menuGroup displayName="Player" icon="/images/players/{model}_nt.png" id="player">
  <setting description="Configure wireless network settings" displayName="WiFi" id="wifi" name="wifi">
   <webview url="http://{ip}:8080/wificfg?noheader=1"/>
  </setting>
  <setting class="text" displayName="Room name" id="nodename" name="nodename" url="/Name" value="{node_name}"/>
  <setting class="list" displayName="Indicator brightness" id="ledbrightness" name="ledbrightness" url="/setting" value="{brightness}">
   <value displayName="Normal" name="default"/>
   <value displayName="Dim" name="dim"/>
   <value displayName="Off" name="off"/>
  </setting>
  <setting class="boolean" displayName="Amplifier Standby" id="amplifierStandby" name="amplifierStandby" url="/setting" value="{standby}"/>
  <setting class="boolean" displayName="Wi-Fi Direct" id="zoneap-enable" name="zoneap-enable" url="/setting" value="{zoneap}"/>
  {capture}
</menuGroup>"#,
            capture = self.menu_capture(),
        )
    }

    fn menu_capture(&self) -> String {
        format!(
            r#"<menuGroup displayName="Customize sources" icon="/images/settings/ic_capture.png" id="capture" url="/setting">
  {capture_0}
  {capture_1}
  {capture_2}
</menuGroup>"#,
            capture_0 = self.menu_capture_input(0),
            capture_1 = self.menu_capture_input(1),
            capture_2 = self.menu_capture_input(2),
        )
    }

    fn menu_capture_input(&self, index: u8) -> String {
        let (name, icon) = match index {
            0 => ("Analog Input", "/images/capture/ic_analoginput.png"),
            1 => ("Optical Input", "/images/capture/ic_opticalinput.png"),
            _ => ("HDMI ARC", "/images/capture/ic_tv.png"),
        };
        let id = format!("capture-input{index}");
        let input_name = self.sv(&format!("{id}-name"), name);
        let preset = self.sv(&format!("{id}-preset"), "movie");
        let autosense = self.sv(&format!("{id}-autosense"), "OFF");
        let latency = self.sv(&format!("{id}-latency"), "50");
        let hide = self.sv(&format!("{id}-hide"), "OFF");
        format!(
            r#"<menuGroup displayName="{name}" icon="{icon}" id="{id}" url="/setting">
  <setting class="text" displayName="Name" id="{id}-name" name="{id}-name" value="{input_name}"/>
  <setting class="iconlist" displayName="Icon" id="{id}-icon" name="{id}-icon" value="{icon}">
   <value icon="{icon}" name="{icon}"/>
  </setting>
  <setting class="list" displayName="Listening Mode" id="{id}-preset" name="{id}-preset" value="{preset}">
   <value displayName="Off" name="off"/>
   <value displayName="Music" name="music"/>
   <value displayName="Movie" name="movie"/>
   <value displayName="Late Night" name="night"/>
  </setting>
  <setting class="boolean" displayName="Auto Sense" id="{id}-autosense" name="{id}-autosense" value="{autosense}"/>
  <setting class="range" displayName="Lip-sync delay" id="{id}-latency" name="{id}-latency" value="{latency}">
   <value max="150" min="50" step="10" units="ms"/>
  </setting>
  <setting class="boolean" displayName="Hide source" id="{id}-hide" name="{id}-hide" value="{hide}"/>
</menuGroup>"#
        )
    }

    fn menu_ir_remote(&self) -> String {
        let ip = self.ip;
        format!(
            r#"<menuGroup displayName="IR remote" icon="/images/settings/ic_irremote.png" id="ir_remote">
  {bluos_remote}
  <setting displayName="IR Learning" id="ir_trigger">
   <webview url="http://{ip}:8080/triggercfg?noheader=1"/>
  </setting>
</menuGroup>"#,
            bluos_remote = self.menu_bluos_remote(),
        )
    }

    fn menu_bluos_remote(&self) -> String {
        let enabled = self.sv("bluos_remote_enable", "ON");
        let channel = self.sv("bluos_remote_channel", "0");
        format!(
            r#"<menuGroup description="On" displayName="BluOS Remote" id="bluos_remote" url="/setting">
  <setting class="boolean" displayName="Enable BluOS Remote" id="bluos_remote_enable" name="bluos_remote_enable" value="{enabled}"/>
  <setting class="list" displayName="IR Channel" id="bluos_remote_channel" name="bluos_remote_channel" value="{channel}">
   <value displayName="Channel 0" name="0"/>
   <dependsOn name="bluos_remote_enable" value="ON"/>
  </setting>
</menuGroup>"#
        )
    }

    fn menu_proximity(&self) -> String {
        let enabled = self.sv("proximity_enable", "ON");
        let timeout = self.sv("proximity_timeout", "5");
        format!(
            r#"<menuGroup description="On" displayName="Proximity" icon="/images/settings/ic_indicatorlight.png" id="proximity" url="/setting">
  <setting class="boolean" displayName="Enable Proximity" id="proximity_enable" name="proximity_enable" value="{enabled}"/>
  <setting class="range" displayName="Proximity Timeout" id="proximity_timeout" name="proximity_timeout" value="{timeout}">
   <value max="10" min="2" step="1" units="s"/>
   <dependsOn name="proximity_enable" value="ON"/>
  </setting>
</menuGroup>"#
        )
    }

    fn menu_library(&self) -> String {
        let resize = self.sv("resizeall", "OFF");
        let server = self.sv("server", "OFF");
        let ip = self.ip;
        format!(
            r#"<menuGroup displayName="Music library" icon="/images/settings/ic_musiclibrary.png" id="library">
  <setting description="//192.168.178.100/data-movies/Music" displayName="Network shares" id="sharecfg">
   <webview url="http://{ip}:8080/sharecfg?noheader=1"/>
  </setting>
  <setting class="button" description="Reindex your library" displayName="Reindex music collection" id="reindex" name="reindex" url="/Reindex"/>
  <setting class="boolean" displayName="Optimize Artwork" id="resizeall" name="resizeall" url="/setting" value="{resize}"/>
  <setting class="boolean" displayName="Enable Server Mode" id="server" name="server" url="/setting" value="{server}"/>
</menuGroup>"#
        )
    }
}

struct RequestHead {
    method: String,
    path: String,
    query: Vec<(String, String)>,
    body: Vec<u8>,
}

impl RequestHead {
    fn param(&self, key: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    fn body_params(&self) -> Vec<(String, String)> {
        parse_query(&String::from_utf8_lossy(&self.body))
    }

    fn query_string(&self) -> Option<String> {
        if self.query.is_empty() {
            return None;
        }

        let mut out = String::from("?");
        for (i, (k, v)) in self.query.iter().enumerate() {
            if i > 0 {
                out.push('&');
            }
            out.push_str(k);
            out.push('=');
            out.push_str(v);
        }

        Some(out)
    }
}

fn parse_query(q: &str) -> Vec<(String, String)> {
    q.split('&')
        .filter(|part| !part.is_empty())
        .filter_map(|pair| {
            let mut kv = pair.splitn(2, '=');
            let k = kv.next()?;
            let v = kv.next().unwrap_or("");
            Some((k.to_owned(), v.to_owned()))
        })
        .collect()
}

fn xml_response(body: &str) -> Vec<u8> {
    http_response(200, "text/xml; charset=utf-8", body.as_bytes())
}

fn html_response(body: &str) -> Vec<u8> {
    http_response(200, "text/html; charset=utf-8", body.as_bytes())
}

fn empty_response(status: u16) -> Vec<u8> {
    http_response(status, "text/plain; charset=utf-8", b"")
}

fn http_response(status: u16, content_type: &str, body: &[u8]) -> Vec<u8> {
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "OK",
    };
    let mut out = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         \r\n",
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

async fn read_request_head(stream: &mut TcpStream) -> std::io::Result<RequestHead> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 512];
    loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(header_end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head_end = header_end + 4;
            let head = String::from_utf8_lossy(&buf[..header_end]);
            let request_line = head.lines().next().unwrap_or("");
            let mut parts = request_line.split_whitespace();
            let method = parts.next().unwrap_or("").to_string();
            let target = parts.next().unwrap_or("").to_string();
            if method.is_empty() || target.is_empty() {
                return Err(std::io::Error::other("malformed request line"));
            }

            let (path, query) = match target.split_once('?') {
                Some((p, q)) => (p.to_string(), parse_query(q)),
                None => (target, Vec::new()),
            };

            let content_length = head
                .lines()
                .find_map(|line| {
                    let line = line.trim();
                    if line.to_ascii_lowercase().starts_with("content-length:") {
                        line.split_once(':')
                            .and_then(|(_, v)| v.trim().parse::<usize>().ok())
                    } else {
                        None
                    }
                })
                .unwrap_or(0);

            let mut body = buf[head_end..].to_vec();
            while body.len() < content_length {
                let n = stream.read(&mut chunk).await?;
                if n == 0 {
                    break;
                }
                body.extend_from_slice(&chunk[..n]);
            }
            body.truncate(content_length);

            return Ok(RequestHead {
                method,
                path,
                query,
                body,
            });
        }

        if buf.len() > 65536 {
            return Err(std::io::Error::other("request head too large"));
        }
    }
}

fn parse_endpoints(req: &RequestHead) -> (Vec<IpAddr>, Vec<u16>) {
    let ips = req
        .param("slaves")
        .map(|s| {
            s.split(',')
                .filter_map(|p| p.trim().parse::<IpAddr>().ok())
                .collect()
        })
        .unwrap_or_default();
    let ports = req
        .param("ports")
        .map(|s| {
            s.split(',')
                .filter_map(|p| p.trim().parse::<u16>().ok())
                .collect()
        })
        .unwrap_or_default();
    (ips, ports)
}

fn route(device: &Device, req: &RequestHead, is_web: bool) -> Vec<u8> {
    tracing::debug!(
        method = %req.method,
        path = %req.path,
        query = %req.query_string().as_deref().unwrap_or("N/A"),
        "handling request"
    );

    if req.method != "GET" && req.method != "POST" {
        return empty_response(405);
    }

    if req.path.starts_with("/images/") {
        return http_response(200, "image/png", TEST_IMAGE);
    }

    let before = device.snapshot();
    let response = match req.path.as_str() {
        "/Status" => xml_response(&device.status_xml()),
        "/SyncStatus" => xml_response(&device.sync_status_xml()),
        "/proxyToSlave" => xml_response(&device.sync_status_xml()),
        "/Volume" => handle_volume(device, req),
        "/Settings" => xml_response(&device.settings_xml(req.param("id"))),
        "/RadioBrowse" => xml_response(&device.input_selection_xml()),
        "/Presets" => xml_response(&device.presets_xml()),
        "/Preset" => {
            if let Some(id) = req.param("id").and_then(|v| v.parse::<usize>().ok()) {
                device.load_preset(id);
            }
            empty_response(200)
        }
        "/Play" => {
            device.play(req.param("url"));
            empty_response(200)
        }
        "/Pause" => {
            device.pause();
            empty_response(200)
        }
        "/Stop" => {
            device.stop();
            empty_response(200)
        }
        "/Skip" => {
            device.step_track(1);
            empty_response(200)
        }
        "/Back" => {
            device.step_track(-1);
            empty_response(200)
        }
        "/AddSlave" => {
            let (ips, ports) = parse_endpoints(req);
            device.add_slaves(&ips, &ports);
            empty_response(200)
        }
        "/RemoveSlave" => {
            let (ips, ports) = parse_endpoints(req);
            device.remove_slaves(&ips, &ports);
            xml_response(&device.sync_status_xml())
        }
        "/SlaveVolume" => empty_response(200),
        "/alsa_setting" | "/audiomodes" | "/setting" | "/Name" => {
            for (key, value) in req.body_params() {
                device.apply_setting(&key, &value);
            }
            empty_response(200)
        }
        "/diagnostics" if is_web => html_response(&device.diagnostics_html()),
        _ => empty_response(404),
    };

    device.log_changes(&before);

    response
}

fn handle_volume(device: &Device, req: &RequestHead) -> Vec<u8> {
    if let Some(level) = req.param("level").and_then(|v| v.parse::<i32>().ok()) {
        device.set_volume_level(level);
    }
    if let Some(db) = req.param("db").and_then(|v| v.parse::<f64>().ok()) {
        device.step_volume(db);
    }
    if let Some(mute) = req.param("mute").and_then(|v| v.parse::<u8>().ok()) {
        device.set_mute(mute != 0);
    }
    xml_response(&device.volume_xml())
}

async fn bind(port: u16) -> anyhow::Result<TcpListener> {
    Ok(TcpListener::bind(SocketAddr::V4(SocketAddrV4::new(
        Ipv4Addr::UNSPECIFIED,
        port,
    )))
    .await
    .context(format!("cannot bind to port {port}"))?)
}

async fn handle_stream(device: Device, mut stream: TcpStream) -> anyhow::Result<()> {
    let req = match read_request_head(&mut stream).await {
        Ok(req) => req,
        Err(_) => return Ok(()),
    };

    if let Some(etag) = req.param("etag").and_then(|v| v.parse::<u64>().ok())
        && let Some(timeout_secs) = req.param("timeout").and_then(|v| v.parse::<u64>().ok())
        && timeout_secs > 0
        && etag == device.current_etag()
    {
        let mut rx = device.etag_watch.subscribe();
        timeout(tokio::time::Duration::from_secs(timeout_secs), rx.changed())
            .await
            .ok();
    }

    let is_web = stream
        .local_addr()
        .map(|a| a.port())
        .ok()
        .is_some_and(|port| port == device.web_port);
    let response = route(&device, &req, is_web);
    stream.write_all(&response).await?;
    stream.shutdown().await.ok();
    Ok(())
}
