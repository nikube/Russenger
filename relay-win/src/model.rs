use crate::db::Db;
use serde_json::Value;
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Default, Clone)]
pub struct Thread {
    pub id: String,
    pub name: String,
    pub snippet: String,
    pub picture: String,
    pub last_activity: f64,
    pub unread: bool,
    pub muted: bool,
    pub contact: Option<String>,
    /// Messenger thread kind (5 = marketplace, 17-21 = community folder / channels)
    pub ttype: i64,
    /// id of the community a channel belongs to ("" / "0" / "-1" = none)
    pub parent: String,
    /// "inbox" | "requests" | "archived" | "spam" | "hidden" ("" = unknown, treated as inbox)
    pub folder: String,
    /// Local watermark (ms) up to which the user has read this conversation.
    pub read_up_to: f64,
    /// Watermark (ms) already sent to / confirmed by the server.
    pub synced_read_up_to: f64,
}

impl Thread {
    pub fn has_group_type(&self) -> bool {
        Self::is_group_type(self.ttype)
    }

    fn is_group_type(kind: i64) -> bool {
        matches!(kind, 2 | 3 | 8 | 11 | 16..=26 | 150..=155 | 200)
    }

    pub fn has_direct_type(&self) -> bool {
        matches!(self.ttype, 1 | 5 | 7 | 10 | 13 | 15 | 201)
    }

    pub fn is_group(&self) -> bool {
        self.has_group_type() || (!self.has_direct_type() && self.contact.is_none())
    }

    fn normalize_contact(&mut self) {
        if self.has_group_type() {
            self.contact = None;
        }
    }

    fn apply_identity(&mut self, event: &Value) {
        if let Some(kind) = event["ttype"].as_i64().filter(|kind| *kind > 0) {
            // Preserve a specific group kind when an encrypted snapshot only knows it is a group.
            if !self.has_group_type() || (kind != 16 && Self::is_group_type(kind)) {
                self.ttype = kind;
            }
        }
        if let Some(contact) = opt(event, "contact") {
            self.contact = Some(contact);
        }
        self.normalize_contact();
    }
}

#[derive(Default, Clone)]
pub struct Community {
    pub name: String,
    pub description: String,
    pub picture: String,
    pub members: i64,
}

/// A shared link / reel / post card (Messenger "XMA" attachment) — not a picture the user sent.
#[derive(Clone, Default)]
pub struct LinkPreview {
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub source: String,
    pub url: String,
    pub image: String,
}

impl LinkPreview {
    pub fn to_json(&self) -> String {
        serde_json::json!({"t": self.title, "s": self.subtitle, "d": self.description, "src": self.source, "u": self.url, "i": self.image}).to_string()
    }
    pub fn from_json(j: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(j).ok()?;
        let g = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        Some(Self { title: g("t"), subtitle: g("s"), description: g("d"), source: g("src"), url: g("u"), image: g("i") })
    }
    /// Host name of the link, for display.
    pub fn domain(&self) -> String {
        let u = self.url.trim_start_matches("https://").trim_start_matches("http://");
        u.split('/').next().unwrap_or("").trim_start_matches("www.").to_string()
    }
}

#[derive(Clone, Default)]
pub struct Message {
    pub id: String,
    pub sender: String,
    pub text: String,
    pub ts: f64,
    pub system: bool,
    pub reply_text: Option<String>,
    pub reply_id: Option<String>,
    pub reply_ts: f64,
    pub media_kind: Option<String>,
    /// http(s) URL or a local file path
    pub media_ref: Option<String>,
    pub reactions: Vec<(String, String)>,
    pub pending: bool,
    pub link: Option<LinkPreview>,
    /// Set on the local copy of an attachment or sticker until the server has it.
    pub upload: Option<Upload>,
}

#[derive(Clone, Default)]
pub struct Upload {
    /// Part of the file handed to the network, 0..=1; None while waiting its turn.
    pub progress: Option<f32>,
    pub error: Option<String>,
}

pub const PAGE: usize = 200;
pub const DAY_MS: f64 = 86_400_000.0;
/// Older than this, a message flagged live is a replay and gets no toast.
const NOTIFY_MAX_AGE_MS: f64 = 10.0 * 60_000.0;
const TYPING_TIMEOUT: Duration = Duration::from_secs(10);

/// Placeholder texts the helper uses for attachment-only messages.
pub fn is_placeholder(text: &str) -> bool {
    matches!(text, "📷 Photo" | "💟 Sticker" | "🎬 Video" | "🎤 Voice message" | "📎 File" | "📎 Attachment" | "🔗 Link" | "[Tệp đính kèm]")
}

#[derive(Default)]
pub struct Store {
    pub self_id: String,
    pub self_name: String,
    pub ready: bool,
    pub need_login: bool,
    pub exited: bool,
    pub last_error: Option<String>,
    pub contacts: HashMap<String, String>,
    pub avatars: HashMap<String, String>,
    pub threads: HashMap<String, Thread>,
    /// Requested mute state and deadline. Only server updates are persisted.
    pub pending_mutes: HashMap<String, (bool, Instant)>,
    pub mute_error: Option<String>,
    pub messages: HashMap<String, Vec<Message>>,
    /// Thread ID -> sender ID -> time when their typing indicator expires.
    pub typing: HashMap<String, HashMap<String, Instant>>,
    pub presence: HashMap<String, bool>,
    /// (title, body) pairs produced by live incoming messages, drained by the UI for toasts
    pub notifications: Vec<(String, String, String)>,
    /// Ids of the messages that already produced a toast, so one delivered again stays quiet.
    notified: std::collections::HashSet<String>,
    /// stickers seen in chats, newest first: (sticker id, picture address)
    pub stickers: Vec<(String, String)>,
    /// per thread: time up to which the other person has read our messages
    pub seen: std::collections::HashMap<String, f64>,
    pub db: Option<Db>,
    /// Received messages not known to be on disk yet: written in the transaction still open, or
    /// refused by the database. An encrypted message is delivered once, so they are kept to retry.
    unsaved: Vec<(String, Message)>,
    save_failed: bool,
    /// "" (unknown) | "none" | "needPIN" | "restored" | "error"
    pub history_state: String,
    pub history_error: Option<String>,
    pub history_attempts: Option<i64>,
    pub history_busy: bool,
    /// Threads whose server history has no older messages left.
    pub history_done: std::collections::HashSet<String>,
    /// Per thread, once a quoted message was opened further up: id of the oldest line of the
    /// block that reaches the newest message without a gap. "Load earlier" continues from it.
    history_floor: HashMap<String, String>,
    /// message id -> (kind, url or local path); media events can precede their message
    pub media: HashMap<String, (String, String)>,
    /// message id -> link card (events can precede their message, like media)
    pub links: HashMap<String, LinkPreview>,
    pub communities: HashMap<String, Community>,
    pub first_names: HashMap<String, String>,
    /// Max message timestamp per thread stored before this session synced, used to forward-backfill gaps.
    pub pre_sync_max_ts: HashMap<String, f64>,
    /// Redirect map when an unprefixed / hybrid thread id merges into its canonical "e:<id>" thread.
    pub merged_threads: HashMap<String, String>,
    /// thread id -> Vec<(contact_id, nickname)> for group/thread @mention autocomplete.
    pub participants: HashMap<String, Vec<(String, String)>>,
    pub loaded_participants: std::collections::HashSet<String>,
}

fn s(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(x)) => x.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}
fn opt(v: &Value, k: &str) -> Option<String> {
    let x = s(v, k);
    if x.is_empty() { None } else { Some(x) }
}
fn f(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(0.0)
}
fn b(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}

impl Store {
    pub fn with_db(db: Option<Db>) -> Self {
        let mut st = Store::default();
        if let Some(db) = &db {
            // known before the helper connects, so own messages are on the right from the first frame
            st.self_id = db.get_setting("account").unwrap_or_default();
            st.pre_sync_max_ts = db.max_message_ts_by_thread();
            for mut t in db.load_threads() {
                if t.has_group_type() && t.contact.is_some() {
                    t.normalize_contact();
                    db.save_thread(&t);
                }
                st.threads.insert(t.id.clone(), t);
            }
            for (id, kind, r) in db.load_media() {
                st.media.insert(id, (kind, r));
            }
            for (id, c) in db.load_communities() {
                st.communities.insert(id, c);
            }
            for (id, j) in db.load_links() {
                if let Some(l) = LinkPreview::from_json(&j) {
                    st.links.insert(id, l);
                }
            }
            for (id, (name, avatar)) in db.load_contacts() {
                if !name.is_empty() {
                    st.contacts.insert(id.clone(), name);
                }
                if !avatar.is_empty() {
                    st.avatars.insert(id, avatar);
                }
            }
        }
        st.stickers = db.as_ref().map(|d| d.load_stickers(60)).unwrap_or_default();
        st.db = db;
        // Heal any split threads where an encrypted thread "e:<id>" also left rows under plain "<id>".
        let e2ee_ids: Vec<String> = st.threads.keys().filter(|k| k.starts_with("e:")).cloned().collect();
        // one transaction: in autocommit this is six writes per encrypted chat before the first frame
        if let Some(db) = &st.db {
            db.begin();
        }
        for eid in e2ee_ids {
            let raw = eid.trim_start_matches("e:").to_string();
            st.merge_thread(&raw, &eid);
        }
        if let Some(db) = &st.db {
            db.commit();
        }
        st
    }

    /// Ends the transaction around a batch of events. False when received messages could not be
    /// written: they stay in `unsaved` and are written again with the next batch or `retry_save`.
    pub fn commit(&mut self) -> bool {
        let Some(db) = &self.db else { return true };
        if self.save_failed {
            // A failed commit may have rolled the whole batch back, so every kept line goes in again.
            self.save_failed = self.unsaved.iter().filter(|(thread, m)| !db.save_message(thread, m)).count() > 0;
        }
        self.save_failed |= !db.commit();
        if !self.save_failed {
            self.unsaved.clear();
        }
        !self.save_failed
    }

    /// Writes the kept messages again without waiting for the helper's next event. None when
    /// there was nothing to retry.
    pub fn retry_save(&mut self) -> Option<bool> {
        if !self.save_failed {
            return None;
        }
        self.db.as_ref()?.begin();
        Some(self.commit())
    }

    /// A deleted chat must not come back with the messages still waiting to be written.
    pub fn forget_unsaved(&mut self, thread: &str) {
        self.unsaved.retain(|(th, _)| th != thread);
    }

    pub fn canonical_thread(&self, th: &str) -> String {
        if let Some(to) = self.merged_threads.get(th) {
            return to.clone();
        }
        if !th.is_empty() && !th.starts_with("e:") {
            let eid = format!("e:{th}");
            if self.threads.contains_key(&eid) {
                return eid;
            }
        }
        th.to_string()
    }

    pub fn request_mute(&mut self, id: String, muted: bool) {
        self.mute_error = None;
        self.pending_mutes.insert(id, (muted, Instant::now() + Duration::from_secs(30)));
    }

    pub fn expire_mutes(&mut self, now: Instant) {
        self.pending_mutes.retain(|id, (_, deadline)| {
            if now >= *deadline {
                self.mute_error = Some(id.clone());
                return false;
            }
            true
        });
    }

    /// Merge a duplicate plain/hybrid thread into its canonical encrypted thread, preserving messages and metadata.
    pub fn merge_thread(&mut self, from: &str, to: &str) {
        if from.is_empty() || to.is_empty() || from == to {
            return;
        }
        // Every encrypted message comes with a thread row that asks for this merge again.
        if self.merged_threads.get(from).is_some_and(|known| known == to)
            && !self.threads.contains_key(from)
            && !self.messages.contains_key(from)
            && !self.participants.contains_key(from)
            && !self.typing.contains_key(from)
            && !self.pre_sync_max_ts.contains_key(from)
        {
            return;
        }
        self.merged_threads.insert(from.to_string(), to.to_string());
        for (thread, _) in self.unsaved.iter_mut().filter(|(thread, _)| thread == from) {
            *thread = to.to_string();
        }
        if let Some(request) = self.pending_mutes.remove(from) {
            self.pending_mutes.entry(to.to_string()).or_insert(request);
        }
        if let Some(floor) = self.history_floor.remove(from) {
            self.history_floor.insert(to.to_string(), floor);
        }
        if let Some(senders) = self.typing.remove(from) {
            let merged = self.typing.entry(to.to_string()).or_default();
            for (sender, deadline) in senders {
                let existing = merged.entry(sender).or_insert(deadline);
                *existing = (*existing).max(deadline);
            }
        }
        if let Some(ts) = self.pre_sync_max_ts.remove(from) {
            let e = self.pre_sync_max_ts.entry(to.to_string()).or_insert(0.0);
            if ts > *e {
                *e = ts;
            }
        }
        if let Some(old_t) = self.threads.remove(from) {
            let t = self.threads.entry(to.to_string()).or_default();
            if t.id.is_empty() {
                t.id = to.to_string();
            }
            if t.name.is_empty() && !old_t.name.is_empty() {
                t.name = old_t.name;
            }
            if t.picture.is_empty() && !old_t.picture.is_empty() {
                t.picture = old_t.picture;
            }
            if t.contact.is_none() {
                t.contact = old_t.contact;
            }
            if t.ttype == 0 || (Thread::is_group_type(old_t.ttype) && !t.has_group_type()) {
                t.ttype = old_t.ttype;
            }
            if t.folder.is_empty() && !old_t.folder.is_empty() {
                t.folder = old_t.folder;
                t.parent = old_t.parent;
            }
            t.normalize_contact();
            t.muted |= old_t.muted;
            t.read_up_to = t.read_up_to.max(old_t.read_up_to);
            t.synced_read_up_to = t.synced_read_up_to.max(old_t.synced_read_up_to);
            if old_t.last_activity > t.last_activity {
                t.last_activity = old_t.last_activity;
                if !old_t.snippet.is_empty() {
                    t.snippet = old_t.snippet;
                }
            }
            if t.read_up_to > 0.0 && t.last_activity <= t.read_up_to + 999.0 {
                t.unread = false;
            } else if old_t.unread && old_t.last_activity > t.read_up_to + 999.0 {
                t.unread = true;
            }
        }
        // Lines that exist only in memory (still sending, or everything without a database) must
        // survive when the destination chat is not open yet.
        let mut orphans = Vec::new();
        if let Some(old_msgs) = self.messages.remove(from) {
            if let Some(list) = self.messages.get_mut(to) {
                for m in old_msgs {
                    if !list.iter().any(|x| x.id == m.id) {
                        list.push(m);
                    }
                }
                list.sort_by(|a, b| a.ts.total_cmp(&b.ts).then_with(|| a.id.cmp(&b.id)));
            } else if self.db.is_none() {
                self.messages.insert(to.to_string(), old_msgs);
            } else {
                orphans = old_msgs.into_iter().filter(|m| m.pending).collect();
            }
        }
        if let Some(old_parts) = self.participants.remove(from) {
            let dst = self.participants.entry(to.to_string()).or_default();
            for (cid, nick) in old_parts {
                if let Some(ex) = dst.iter_mut().find(|(c, _)| *c == cid) {
                    if ex.1.is_empty() && !nick.is_empty() {
                        ex.1 = nick;
                    }
                } else {
                    dst.push((cid, nick));
                }
            }
        }
        if let Some(db) = &self.db {
            db.merge_threads(from, to);
            if let Some(t) = self.threads.get(to) {
                db.save_thread(t);
            }
        }
        if !orphans.is_empty() {
            self.ensure_loaded(to);
            if let Some(list) = self.messages.get_mut(to) {
                list.extend(orphans);
                list.sort_by(|a, b| a.ts.total_cmp(&b.ts).then_with(|| a.id.cmp(&b.id)));
            }
        }
    }

    fn upsert_participant_mem(&mut self, thread: &str, contact: &str, nickname: &str) {
        if thread.is_empty() || contact.is_empty() || contact == "0" {
            return;
        }
        let list = self.participants.entry(thread.to_string()).or_default();
        if let Some(ex) = list.iter_mut().find(|(c, _)| c == contact) {
            if !nickname.is_empty() {
                ex.1 = nickname.to_string();
            }
        } else {
            list.push((contact.to_string(), nickname.to_string()));
        }
    }

    fn resolve_reply_text(&self, thread: &str, reply_id: &str) -> Option<String> {
        if reply_id.is_empty() {
            return None;
        }
        if let Some(list) = self.messages.get(thread) {
            if let Some(m) = list.iter().find(|m| m.id == reply_id) {
                if !m.text.is_empty() {
                    return Some(m.text.clone());
                }
            }
        }
        self.db.as_ref().and_then(|d| d.find_message_text(reply_id))
    }

    /// Lazily load a thread's stored history and known participants the first time it is opened.
    pub fn ensure_loaded(&mut self, thread: &str) {
        if !self.messages.contains_key(thread) {
            let mut list = self.db.as_ref().map(|d| d.load_messages(thread, PAGE)).unwrap_or_default();
            let cutoff = chrono::Utc::now().timestamp_millis() as f64 - 7.0 * DAY_MS;
            if list.last().is_some_and(|message| message.ts >= cutoff) {
                list.retain(|message| message.ts >= cutoff);
            }
            let list = self.decorate(list);
            self.messages.insert(thread.to_string(), list);
        }
        if self.loaded_participants.insert(thread.to_string()) {
            if let Some(db) = &self.db {
                let stored = db.load_participants(thread);
                let recent = db.recent_senders(thread, 150);
                for (cid, nick) in stored {
                    self.upsert_participant_mem(thread, &cid, &nick);
                }
                for cid in recent {
                    self.upsert_participant_mem(thread, &cid, "");
                }
            }
            if let Some(c) = self.threads.get(thread).and_then(|t| t.contact.clone()) {
                self.upsert_participant_mem(thread, &c, "");
            }
        }
    }

    /// Returns `(contact_id, display_name, optional_nickname)` for everyone in `thread` (excluding self),
    /// ordered with the most recent speakers in `thread` first, then alphabetical by display name.
    pub fn thread_members(&self, thread: &str) -> Vec<(String, String, Option<String>)> {
        let mut last_spoke: HashMap<&str, f64> = HashMap::new();
        if let Some(msgs) = self.messages.get(thread) {
            for m in msgs.iter().filter(|m| !m.system && !m.sender.is_empty()) {
                let e = last_spoke.entry(m.sender.as_str()).or_insert(0.0);
                if m.ts > *e {
                    *e = m.ts;
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        let mut out: Vec<(String, String, Option<String>, f64)> = Vec::new();
        let mut push_id = |cid: &str, nick: &str| {
            if cid.is_empty() || cid == "0" || cid == self.self_id || !seen.insert(cid.to_string()) {
                return;
            }
            let name = self.contacts.get(cid).cloned().unwrap_or_default();
            let display = if !name.is_empty() {
                name
            } else if !nick.is_empty() {
                nick.to_string()
            } else {
                return; // skip unresolved numeric IDs until fetchContact populates their name
            };
            let nick_opt = if !nick.is_empty() && nick != display { Some(nick.to_string()) } else { None };
            let ts = last_spoke.get(cid).copied().unwrap_or(0.0);
            out.push((cid.to_string(), display, nick_opt, ts));
        };

        if let Some(parts) = self.participants.get(thread) {
            for (cid, nick) in parts {
                push_id(cid, nick);
            }
        }
        if let Some(t) = self.threads.get(thread) {
            if let Some(c) = &t.contact {
                push_id(c, "");
            }
        }
        if let Some(msgs) = self.messages.get(thread) {
            for m in msgs.iter().rev() {
                if !m.system {
                    push_id(&m.sender, "");
                }
            }
        }
        out.sort_by(|a, b| {
            b.3.total_cmp(&a.3)
                .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
        });
        out.into_iter().map(|(id, name, nick, _)| (id, name, nick)).collect()
    }

    /// Attach pictures, link cards and reactions kept outside the message rows.
    fn decorate(&self, mut list: Vec<Message>) -> Vec<Message> {
        let mut reactions = HashMap::<String, Vec<(String, String)>>::new();
        if let Some(db) = &self.db {
            let ids: Vec<&str> = list.iter().map(|m| m.id.as_str()).collect();
            for (message, actor, emoji) in db.load_reactions(&ids) {
                reactions.entry(message).or_default().push((actor, emoji));
            }
        }
        for m in list.iter_mut() {
            if let Some((k, r)) = self.media.get(&m.id) {
                m.media_kind = Some(k.clone());
                m.media_ref = Some(r.clone());
            }
            m.link = self.links.get(&m.id).cloned();
            m.reactions = reactions.remove(&m.id).unwrap_or_default();
        }
        list
    }

    pub fn release_inactive_history(&mut self, selected: Option<&str>) {
        // Unconfirmed sends live only in memory. Confirmed rows can be paged back from SQLite.
        if self.db.is_some() {
            self.messages.retain(|thread, rows| selected == Some(thread.as_str()) || rows.iter().any(|m| m.pending));
            self.history_floor.retain(|thread, _| self.messages.contains_key(thread));
        }
    }

    pub fn oldest_loaded_message(&self, thread: &str) -> Option<&Message> {
        let list = self.messages.get(thread)?;
        // The lines loaded around a quoted message sit further up, with a gap below them.
        self.history_floor.get(thread)
            .and_then(|floor| list.iter().find(|message| message.id == *floor && !message.pending))
            .or_else(|| list.iter().find(|message| !message.pending))
    }

    pub fn has_cached_earlier(&self, thread: &str) -> bool {
        self.db.as_ref().is_some_and(|db| {
            !db.load_messages_earlier(thread, self.oldest_loaded_message(thread), 1).is_empty()
        })
    }

    pub fn load_cached_earlier(&mut self, thread: &str) -> usize {
        let oldest = self.oldest_loaded_message(thread);
        let messages = self.db.as_ref()
            .map(|db| db.load_messages_earlier(thread, oldest, PAGE))
            .unwrap_or_default();
        let first = messages.first().map(|message| message.id.clone());
        let added = self.merge_cached_messages(thread, messages);
        if self.history_floor.contains_key(thread) {
            // The floor follows the page; once that page starts the list, the gap is closed.
            let top = self.messages.get(thread).and_then(|list| list.iter().find(|message| !message.pending));
            match first {
                Some(first) if top.is_some_and(|top| top.id != first) => self.history_floor.insert(thread.to_string(), first),
                _ => self.history_floor.remove(thread),
            };
        }
        added
    }

    pub fn reveal_quoted_message(&mut self, thread: &str, reply: &Message) -> Option<String> {
        let id = reply.reply_id.clone().or_else(|| self.db.as_ref()?.unique_quoted_id(thread, reply, reply.reply_text.as_deref()?))?;
        if !self.messages.get(thread).is_some_and(|list| list.iter().any(|message| message.id == id)) {
            // These lines are not joined to the ones already loaded: remember where those stop.
            if !self.history_floor.contains_key(thread) {
                if let Some(oldest) = self.oldest_loaded_message(thread).map(|message| message.id.clone()) {
                    self.history_floor.insert(thread.to_string(), oldest);
                }
            }
            let db = self.db.as_ref()?;
            let original = db.load_message(thread, &id)?;
            let mut messages = db.load_messages_before(thread, original.ts, PAGE / 2);
            if !messages.iter().any(|message| message.id == id) {
                messages.push(original);
            }
            self.merge_cached_messages(thread, messages);
        }
        self.messages.get(thread)?.iter().any(|message| message.id == id).then_some(id)
    }

    fn merge_cached_messages(&mut self, thread: &str, messages: Vec<Message>) -> usize {
        let messages = self.decorate(messages);
        let list = self.messages.entry(thread.to_string()).or_default();
        let old_count = list.len();
        let existing: std::collections::HashSet<_> = list.iter().map(|message| message.id.as_str()).collect();
        let new_messages: Vec<_> = messages.into_iter().filter(|message| !existing.contains(message.id.as_str())).collect();
        list.extend(new_messages);
        if list.len() > old_count {
            list.sort_by(|a, b| a.ts.total_cmp(&b.ts).then_with(|| a.id.cmp(&b.id)));
        }
        list.len() - old_count
    }

    pub fn apply(&mut self, ev: &Value) {
        match s(ev, "type").as_str() {
            "ready" => {
                self.ready = true;
                self.need_login = false;
                if self.self_id.is_empty() {
                    self.self_id = s(ev, "self");
                }
            }
            "self" => {
                self.self_id = s(ev, "id");
                self.self_name = s(ev, "name");
            }
            "needLogin" => self.need_login = true,
            "stickerSeen" => {
                let (id, url) = (s(ev, "stickerId"), s(ev, "url"));
                if !id.is_empty() && !url.is_empty() {
                    self.stickers.retain(|(i, _)| *i != id);
                    self.stickers.insert(0, (id.clone(), url.clone()));
                    self.stickers.truncate(60);
                    if let Some(db) = &self.db {
                        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0);
                        db.save_sticker(&id, &url, now);
                    }
                }
            }
            "seen" => {
                let th = self.canonical_thread(&s(ev, "thread"));
                let ts = f(ev, "ts");
                let e = self.seen.entry(th).or_insert(0.0);
                if ts > *e {
                    *e = ts;
                }
            }
            "read" => {
                let th = self.canonical_thread(&s(ev, "thread"));
                let rts = f(ev, "readUpTo");
                if rts > 0.0 {
                    if let Some(t) = self.threads.get_mut(&th) {
                        t.read_up_to = t.read_up_to.max(rts);
                        t.synced_read_up_to = t.synced_read_up_to.max(rts);
                        if t.last_activity <= t.read_up_to + 999.0 {
                            t.unread = false;
                        }
                        if let Some(db) = &self.db {
                            db.save_thread(t);
                        }
                    }
                }
            }
            "mergeThread" => {
                let (from, to) = (s(ev, "from"), s(ev, "to"));
                self.merge_thread(&from, &to);
            }
            "deleteThread" => {
                let id = self.canonical_thread(&s(ev, "thread"));
                self.threads.remove(&id);
                self.messages.remove(&id);
                self.participants.remove(&id);
                self.forget_unsaved(&id);
                if let Some(db) = &self.db {
                    db.delete_thread(&id);
                }
            }
            "exited" => self.exited = true,
            "muteFailed" => {
                let id = self.canonical_thread(&s(ev, "thread"));
                if self.pending_mutes.get(&id).is_some_and(|(want, _)| *want == b(ev, "muted")) {
                    self.pending_mutes.remove(&id);
                    self.mute_error = Some(id);
                }
            }
            "error" => self.last_error = Some(s(ev, "msg")),
            "sendFailed" => {
                let (thread, tag, msg) = (s(ev, "thread"), s(ev, "clientTag"), s(ev, "msg"));
                // a failed attachment stays in the chat with its error
                if !self.fail_upload(&thread, &tag, &msg) {
                    self.remove_local_echo(&thread, &tag);
                }
                self.last_error = Some(msg);
            }
            "sendProgress" => {
                let progress = f(ev, "progress").clamp(0.0, 1.0) as f32;
                if let Some(upload) = self.upload_mut(&s(ev, "thread"), &s(ev, "clientTag")) {
                    upload.progress = Some(progress);
                }
            }
            "contact" => {
                let (id, name, avatar) = (s(ev, "id"), s(ev, "name"), s(ev, "avatar"));
                if !name.is_empty() {
                    self.contacts.insert(id.clone(), name.clone());
                }
                if !avatar.is_empty() {
                    self.avatars.insert(id.clone(), avatar.clone());
                }
                let first = s(ev, "firstName");
                if !first.is_empty() {
                    self.first_names.insert(id.clone(), first);
                }
                if let Some(db) = &self.db {
                    db.save_contact(&id, &name, &avatar);
                }
            }
            "historyStatus" => {
                self.history_state = s(ev, "state");
                self.history_error = opt(ev, "error");
                self.history_attempts = ev.get("attemptsRemaining").and_then(Value::as_i64);
                self.history_busy = false;
            }
            "historyPage" => {
                self.history_busy = false;
                // "openSegment": only the encrypted archive ended, older plain messages remain.
                if ev["older"].as_bool() != Some(false) && !b(ev, "hasMore") && !b(ev, "openSegment") {
                    self.history_done.insert(self.canonical_thread(&s(ev, "thread")));
                }
            }
            "presence" => {
                self.presence.insert(s(ev, "id"), b(ev, "online"));
            }
            "thread" => {
                // The row sent along with an encrypted message that is delivered a second time
                // carries the time of that delivery: give it the time the message is stored under,
                // or an old line becomes the preview and the chat jumps to the top of the list.
                let first = opt(ev, "msgId")
                    .and_then(|id| self.db.as_ref()?.message_ts(&id))
                    .filter(|first| *first > 0.0 && *first < f(ev, "lastActivity"));
                let redelivered = first.map(|first| {
                    let mut row = ev.clone();
                    row["lastActivity"] = first.into();
                    row
                });
                let ev = redelivered.as_ref().unwrap_or(ev);
                let raw_id = s(ev, "id");
                let id = if raw_id.starts_with("e:") {
                    let plain = raw_id.trim_start_matches("e:").to_string();
                    self.merge_thread(&plain, &raw_id);
                    if let Some(mf) = opt(ev, "mergeFrom") {
                        self.merge_thread(&mf, &raw_id);
                    }
                    raw_id
                } else {
                    self.canonical_thread(&raw_id)
                };
                let is_partial = b(ev, "partial");
                let from_lightspeed = ev.get("folder").is_some();
                let t = self.threads.entry(id.clone()).or_default();
                t.id = id;
                t.apply_identity(ev);
                if let Some(remote_muted) = ev.get("muted").and_then(Value::as_bool) {
                    t.muted = remote_muted;
                    if self.pending_mutes.get(&t.id).is_some_and(|(want, _)| *want == remote_muted) {
                        self.pending_mutes.remove(&t.id);
                    }
                    if self.mute_error.as_ref() == Some(&t.id) {
                        self.mute_error = None;
                    }
                    if remote_muted {
                        self.notifications.retain(|(thread, _, _)| thread != &t.id);
                    }
                }
                if is_partial {
                    if ev.get("name").is_some() {
                        let n = s(ev, "name");
                        if !n.is_empty() {
                            t.name = n;
                        }
                    }
                    if ev.get("picture").is_some() {
                        let p = s(ev, "picture");
                        if !p.is_empty() {
                            t.picture = p;
                        }
                    }
                    if ev.get("folder").is_some() {
                        t.folder = s(ev, "folder");
                    }
                    if ev.get("parent").is_some() {
                        t.parent = s(ev, "parent");
                    }
                    let pts = f(ev, "lastActivity");
                    let remote_read = f(ev, "readUpTo");
                    t.read_up_to = t.read_up_to.max(remote_read);
                    t.synced_read_up_to = t.synced_read_up_to.max(remote_read);
                    if pts > t.last_activity {
                        t.last_activity = pts;
                        let psnip = s(ev, "snippet");
                        if !psnip.is_empty() {
                            t.snippet = psnip;
                        }
                    }
                    if let Some(unread) = ev.get("unread").and_then(Value::as_bool) {
                        if unread {
                            if pts > 0.0 && pts >= t.last_activity {
                                t.unread = t.read_up_to == 0.0 || pts > t.read_up_to + 999.0;
                            }
                        } else {
                            t.read_up_to = t.read_up_to.max(pts);
                            if pts == 0.0 || t.last_activity <= t.read_up_to + 999.0 {
                                t.unread = false;
                            }
                        }
                    }
                    if let Some(db) = &self.db {
                        db.save_thread(t);
                    }
                    return;
                }
                let name = s(ev, "name");
                if !name.is_empty() {
                    t.name = name;
                }
                let pic = s(ev, "picture");
                if !pic.is_empty() {
                    t.picture = pic;
                }
                let ev_ts = f(ev, "lastActivity");
                let snip = s(ev, "snippet");
                if ev_ts >= t.last_activity || t.last_activity == 0.0 {
                    if !snip.is_empty() && (ev_ts > t.last_activity || t.snippet.is_empty()) {
                        t.snippet = snip;
                    }
                    if ev_ts > 0.0 {
                        t.last_activity = ev_ts;
                    }
                }
                // WhatsApp events do not supply Lightspeed folders.
                if from_lightspeed {
                    t.folder = s(ev, "folder");
                    t.parent = s(ev, "parent");
                }
                let ev_unread = b(ev, "unread");
                let ev_read_up_to = f(ev, "readUpTo");
                if ev_read_up_to > t.synced_read_up_to {
                    t.synced_read_up_to = ev_read_up_to;
                }
                if ev_read_up_to > t.read_up_to {
                    t.read_up_to = ev_read_up_to;
                }
                if !ev_unread {
                    if ev_ts > 0.0 {
                        t.read_up_to = t.read_up_to.max(ev_ts);
                        if from_lightspeed {
                            t.synced_read_up_to = t.synced_read_up_to.max(ev_ts);
                        }
                    }
                    if t.last_activity <= t.read_up_to + 999.0 {
                        t.unread = false;
                    }
                } else {
                    let check_ts = if ev_ts > 0.0 { ev_ts } else { t.last_activity };
                    if t.read_up_to > 0.0 && check_ts <= t.read_up_to + 999.0 {
                        // Already read locally; keep unread=false and mark server out-of-sync so App re-sends markReadServer.
                        t.unread = false;
                        if from_lightspeed && ev_read_up_to < t.read_up_to {
                            t.synced_read_up_to = ev_read_up_to;
                        }
                    } else {
                        t.unread = true;
                    }
                }
                if let Some(db) = &self.db {
                    db.save_thread(t);
                }
            }
            "community" => {
                let id = s(ev, "id");
                let c = Community {
                    name: s(ev, "name"),
                    description: s(ev, "description"),
                    picture: s(ev, "picture"),
                    members: ev.get("members").and_then(Value::as_i64).unwrap_or(0),
                };
                if !id.is_empty() && !c.name.is_empty() {
                    if let Some(db) = &self.db {
                        db.save_community(&id, &c);
                    }
                    self.communities.insert(id, c);
                }
            }
            "participant" => {
                let th = self.canonical_thread(&s(ev, "thread"));
                let c = s(ev, "contact");
                let nick = s(ev, "nickname");
                if !th.is_empty() && !c.is_empty() && c != "0" {
                    self.upsert_participant_mem(&th, &c, &nick);
                    if let Some(db) = &self.db {
                        db.save_participant(&th, &c, &nick);
                    }
                    if c != self.self_id {
                        if let Some(t) = self.threads.get_mut(&th) {
                            if t.contact.is_none() && t.has_direct_type() {
                                t.contact = Some(c);
                            }
                        }
                    }
                }
            }
            "removeParticipant" => {
                let th = self.canonical_thread(&s(ev, "thread"));
                let c = s(ev, "contact");
                if let Some(list) = self.participants.get_mut(&th) {
                    list.retain(|(cid, _)| cid != &c);
                }
                if let Some(db) = &self.db {
                    db.remove_participant(&th, &c);
                }
            }
            "message" => {
                let thread = self.canonical_thread(&s(ev, "thread"));
                let reply_id = opt(ev, "replyToId");
                let reply_text = opt(ev, "replyToText")
                    .or_else(|| reply_id.as_deref().and_then(|id| self.resolve_reply_text(&thread, id)));
                let mut m = Message {
                    id: s(ev, "id"),
                    sender: s(ev, "sender"),
                    text: s(ev, "text"),
                    ts: f(ev, "ts"),
                    system: b(ev, "system"),
                    reply_text,
                    reply_id,
                    reply_ts: f(ev, "replyToTs"),
                    ..Default::default()
                };
                // A message already stored keeps its time: one delivered a second time (after a
                // reconnect, or resent because it could not be decrypted) carries the time of that
                // delivery, and would jump to the end of the chat, replace the chat list preview
                // and notify again.
                if let Some(first) = self.db.as_ref().and_then(|db| db.message_ts(&m.id)).filter(|first| *first > 0.0 && *first < m.ts) {
                    m.ts = first;
                }
                if !m.system && !m.sender.is_empty() {
                    self.upsert_participant_mem(&thread, &m.sender, "");
                }
                // the media event usually arrives before its message
                if let Some((k, r)) = self.media.get(&m.id) {
                    m.media_kind = Some(k.clone());
                    m.media_ref = Some(r.clone());
                } else if let Some(sticker) = opt(ev, "stickerId") {
                    let picture = self.stickers.iter().find(|(id, _)| id == &sticker).map(|(_, url)| url.clone())
                        .or_else(|| self.db.as_ref()?.sticker_url(&sticker));
                    if let Some(picture) = picture {
                        m.media_kind = Some("sticker".into());
                        m.media_ref = Some(picture.clone());
                        self.media.insert(m.id.clone(), ("sticker".into(), picture.clone()));
                        if let Some(db) = &self.db {
                            db.set_media(&m.id, "sticker", &picture);
                        }
                    }
                }
                m.link = self.links.get(&m.id).cloned();
                let from_other = !self.self_id.is_empty() && m.sender != self.self_id;
                if let Some(db) = &self.db {
                    let saved = db.save_message(&thread, &m);
                    if !saved || db.in_transaction() {
                        self.save_failed |= !saved;
                        self.unsaved.push((thread.clone(), m.clone()));
                    }
                }
                let (live, text, sender, msg_ts) = (b(ev, "live"), m.text.clone(), m.sender.clone(), m.ts);
                let notify_message = !m.system && !sender.is_empty();
                // A pushed message can precede the corresponding thread metadata.
                if !thread.is_empty() && !self.threads.contains_key(&thread)
                    && !m.system && msg_ts >= chrono::Utc::now().timestamp_millis() as f64 - DAY_MS
                {
                    let mut provisional = Thread { id: thread.clone(), ..Default::default() };
                    if thread.starts_with("e:") {
                        provisional.contact = opt(ev, "contact");
                    }
                    self.threads.insert(thread.clone(), provisional);
                }
                // Own message (from this app or our phone) implies we have read up to msg_ts.
                if !self.self_id.is_empty() && m.sender == self.self_id && msg_ts > 0.0 {
                    if let Some(t) = self.threads.get_mut(&thread) {
                        t.read_up_to = t.read_up_to.max(msg_ts);
                        if t.last_activity <= t.read_up_to + 999.0 {
                            t.unread = false;
                        }
                        if let Some(db) = &self.db {
                            db.save_thread(t);
                        }
                    }
                }
                // the chat list preview and ordering follow the newest message
                self.bump_preview(&thread, &sender, &text, msg_ts);
                // Not opened yet: the DB copy is enough, history is loaded on open.
                if let Some(list) = self.messages.get_mut(&thread) {
                    if let Some(old) = list.iter_mut().find(|x| x.id == m.id) {
                        let (r, mk, mr) = (std::mem::take(&mut old.reactions), old.media_kind.take(), old.media_ref.take());
                        let (nk, nr, nl) = (m.media_kind.clone(), m.media_ref.clone(), m.link.clone());
                        let old_link = old.link.take();
                        let old_reply = old.reply_text.take();
                        let old_reply_id = old.reply_id.take();
                        let old_reply_ts = old.reply_ts;
                        let old_text = std::mem::take(&mut old.text);
                        *old = m;
                        if old.text.is_empty() && !old_text.is_empty() {
                            old.text = old_text;
                        }
                        old.reply_text = old.reply_text.take().or(old_reply);
                        old.reply_id = old.reply_id.take().or(old_reply_id);
                        if old.reply_ts <= 0.0 {
                            old.reply_ts = old_reply_ts;
                        }
                        old.reactions = r;
                        old.media_kind = nk.or(mk);
                        old.media_ref = nr.or(mr);
                        old.link = nl.or(old_link);
                    } else {
                        let idx = list.partition_point(|old| old.ts.total_cmp(&m.ts).then_with(|| old.id.cmp(&m.id)).is_lt());
                        list.insert(idx, m);
                    }
                }
                if live && from_other {
                    let already_read = self
                        .threads
                        .get(&thread)
                        .map(|t| t.read_up_to > 0.0 && msg_ts > 0.0 && msg_ts <= t.read_up_to + 999.0)
                        .unwrap_or(false);
                    if !already_read {
                        let muted = self.threads.get(&thread).map(|t| t.muted).unwrap_or(false);
                        if let Some(t) = self.threads.get_mut(&thread) {
                            t.unread = true;
                            if let Some(db) = &self.db {
                                db.save_thread(t);
                            }
                        }
                        // The socket replays the backlog as "live" after a long sleep or disconnect:
                        // those still count as unread, but a toast for an old message is noise.
                        let stale = msg_ts > 0.0 && msg_ts < chrono::Utc::now().timestamp_millis() as f64 - NOTIFY_MAX_AGE_MS;
                        // Only an id that already had its toast is a duplicate: a line first stored
                        // as the "could not be decrypted" placeholder was never announced.
                        if !muted && notify_message && !stale && self.notified.insert(s(ev, "id")) {
                            let title = self
                                .threads
                                .get(&thread)
                                .map(|t| self.display_name(t))
                                .unwrap_or_else(|| self.sender_name(&sender));
                            let preview = if text.trim().is_empty() {
                                crate::i18n::tr!("Tin nhắn mới", "New message").to_owned()
                            } else {
                                text
                            };
                            self.notifications.push((thread.clone(), title, preview));
                        }
                    }
                }
            }
            "linkurl" => {
                // just the url of a link card (from its CTA row)
                let (id, url) = (s(ev, "id"), s(ev, "url"));
                if !url.is_empty() {
                    let l = self.links.entry(id.clone()).or_default();
                    l.url = url.clone();
                    let json = l.to_json();
                    if let Some(db) = &self.db {
                        db.set_link(&id, &json);
                    }
                    let snapshot = l.clone();
                    for list in self.messages.values_mut() {
                        if let Some(m) = list.iter_mut().find(|m| m.id == id) {
                            m.link = Some(snapshot.clone());
                        }
                    }
                }
            }
            "link" => {
                let id = s(ev, "id");
                let l = LinkPreview {
                    title: s(ev, "title"),
                    subtitle: s(ev, "subtitle"),
                    description: s(ev, "description"),
                    source: s(ev, "source"),
                    url: s(ev, "url"),
                    image: s(ev, "image"),
                };
                let mut l = l;
                // the CTA row that carries the url may have arrived first
                if l.url.is_empty() {
                    if let Some(old) = self.links.get(&id) {
                        l.url = old.url.clone();
                    }
                }
                // earlier versions stored a link's preview picture as a plain image: drop that
                if self.media.remove(&id).is_some() {
                    if let Some(db) = &self.db {
                        db.delete_media(&id);
                    }
                }
                if let Some(db) = &self.db {
                    db.set_link(&id, &l.to_json());
                }
                for list in self.messages.values_mut() {
                    if let Some(m) = list.iter_mut().find(|m| m.id == id) {
                        m.media_kind = None;
                        m.media_ref = None;
                        m.link = Some(l.clone());
                    }
                }
                self.links.insert(id, l);
            }
            "media" => {
                let (id, kind) = (s(ev, "id"), s(ev, "kind"));
                let r = opt(ev, "url").or_else(|| opt(ev, "path"));
                if let Some(r) = r {
                    self.media.insert(id.clone(), (kind.clone(), r.clone()));
                    if let Some(db) = &self.db {
                        db.set_media(&id, &kind, &r);
                    }
                    for list in self.messages.values_mut() {
                        if let Some(m) = list.iter_mut().find(|m| m.id == id) {
                            m.media_kind = Some(kind.clone());
                            m.media_ref = Some(r.clone());
                        }
                    }
                }
            }
            "sent" => {
                // Match by server ID so identical quick sends remain distinct.
                let (tag, id) = (s(ev, "clientTag"), s(ev, "id"));
                let th = self.canonical_thread(&s(ev, "thread"));
                let mut preview = None;
                if let Some(list) = self.messages.get_mut(&th).filter(|_| !tag.is_empty() && !id.is_empty()) {
                    let real_exists = list.iter().any(|m| m.id == id);
                    if real_exists {
                        list.retain(|m| m.id != tag);
                    } else if let Some(m) = list.iter_mut().find(|m| m.id == tag) {
                        m.id = id.clone();
                        m.pending = false;
                        let uploaded = m.upload.take().is_some();
                        if let Some(db) = &self.db {
                            db.save_message(&th, m);
                        }
                        // the server's picture may have arrived first; it outlives our local file
                        if let Some((kind, reference)) = self.media.get(&id).filter(|_| uploaded) {
                            m.media_kind = Some(kind.clone());
                            m.media_ref = Some(reference.clone());
                        }
                        preview = Some((m.sender.clone(), m.text.clone(), m.ts));
                    }
                }
                if let Some((sender, text, ts)) = preview {
                    if self.threads.get(&th).is_some_and(|t| ts >= t.last_activity) {
                        self.bump_preview(&th, &sender, &text, ts);
                    }
                }
            }
            "reaction" => {
                let (id, emoji, actor) = (s(ev, "id"), s(ev, "emoji"), s(ev, "actor"));
                if let Some(db) = &self.db {
                    db.set_reaction(&id, &actor, &emoji);
                }
                for list in self.messages.values_mut() {
                    if let Some(m) = list.iter_mut().find(|m| m.id == id) {
                        m.reactions.retain(|(a, _)| *a != actor);
                        if !emoji.is_empty() {
                            m.reactions.push((actor.clone(), emoji.clone()));
                        }
                    }
                }
            }
            "edit" => {
                let (id, text) = (s(ev, "id"), s(ev, "text"));
                if let Some(db) = &self.db {
                    db.edit_message(&id, &text);
                }
                for (_, m) in self.unsaved.iter_mut().filter(|(_, m)| m.id == id) {
                    m.text = text.clone();
                }
                for list in self.messages.values_mut() {
                    if let Some(m) = list.iter_mut().find(|m| m.id == id) {
                        m.text = text.clone();
                    }
                }
            }
            "delete" => {
                // by id across all threads: the thread key can differ between normal and E2EE forms
                let id = s(ev, "id");
                let prefix = format!("{id}#");
                let thread = self.db.as_ref().and_then(|db| db.message_thread(&id));
                let placeholder = crate::i18n::tr!("Tin nhắn đã bị xóa", "Message deleted");
                if let Some(db) = &self.db {
                    db.delete_message(&id, placeholder);
                }
                self.unsaved.retain(|(_, m)| !m.id.starts_with(&prefix));
                for (_, m) in self.unsaved.iter_mut().filter(|(_, m)| m.id == id) {
                    *m = Message { id: id.clone(), sender: std::mem::take(&mut m.sender), text: placeholder.into(), ts: m.ts, system: true, ..Default::default() };
                }
                let thumb = format!("{id}~t");
                self.media.retain(|k, _| k != &id && k != &thumb && !k.starts_with(&prefix));
                self.links.retain(|k, _| k != &id && !k.starts_with(&prefix));
                for list in self.messages.values_mut() {
                    list.retain(|m| !m.id.starts_with(&prefix));
                    if let Some(m) = list.iter_mut().find(|m| m.id == id) {
                        *m = Message { id: id.clone(), sender: std::mem::take(&mut m.sender), text: placeholder.into(), ts: m.ts, system: true, ..Default::default() };
                    }
                }
                // the chat list preview follows when the unsent message was the one it showed:
                // the newest stored message, and not older than what the server last reported
                let last = thread.as_ref().and_then(|th| self.db.as_ref()?.load_messages(th, 1).pop());
                if let (Some(th), Some(last)) = (thread, last) {
                    let snippet = self.preview_text(&th, &last.sender, &last.text);
                    if let Some(t) = self.threads.get_mut(&th) {
                        if last.id == id && last.ts + 999.0 >= t.last_activity {
                            t.snippet = snippet;
                            if let Some(db) = &self.db {
                                db.save_thread(t);
                            }
                        }
                    }
                }
            }
            "typing" => {
                let thread = self.canonical_thread(&s(ev, "thread"));
                let sender = s(ev, "id");
                if !thread.is_empty() && !sender.is_empty() && sender != "0" && sender != self.self_id {
                    if b(ev, "composing") {
                        self.typing.entry(thread).or_default().insert(sender, Instant::now() + TYPING_TIMEOUT);
                    } else if let Some(senders) = self.typing.get_mut(&thread) {
                        senders.remove(&sender);
                    }
                }
            }
            _ => {}
        }
    }

    /// Update a thread's preview line and activity time when a newer message arrives
    /// (the server only re-sends the thread row occasionally).
    pub fn bump_preview(&mut self, thread: &str, sender: &str, text: &str, ts: f64) {
        if text.is_empty() {
            return;
        }
        let Some(t) = self.threads.get(thread) else { return };
        // Encrypted messages often have second-precision timestamps while the
        // inbox metadata uses milliseconds. Accept the matching preview.
        let tolerance = if thread.starts_with("e:") { 999.0 } else { 0.0 };
        if ts <= 0.0 || ts + tolerance < t.last_activity {
            return;
        }
        let snippet = self.preview_text(thread, sender, text);
        if let Some(t) = self.threads.get_mut(thread) {
            t.last_activity = t.last_activity.max(ts);
            t.snippet = snippet;
            if let Some(db) = &self.db {
                db.save_thread(t);
            }
        }
    }

    /// The chat list line for a message: "Bạn: …" for own ones, "Name: …" in groups.
    fn preview_text(&self, thread: &str, sender: &str, text: &str) -> String {
        let group = self.threads.get(thread).is_some_and(|t| t.is_group());
        if sender == self.self_id {
            format!("Bạn: {text}")
        } else if group {
            let who = self
                .first_names
                .get(sender)
                .cloned()
                .or_else(|| self.contacts.get(sender).map(|n| n.split_whitespace().next().unwrap_or("").to_string()))
                .unwrap_or_default();
            if who.is_empty() { text.to_string() } else { format!("{who}: {text}") }
        } else {
            text.to_string()
        }
    }

    pub fn add_local_echo(&mut self, thread: &str, tag: &str, text: &str, quote: Option<(&str, &str)>) {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as f64)
            .unwrap_or(0.0);
        self.ensure_loaded(thread);
        self.messages.entry(thread.to_string()).or_default().push(Message {
            id: tag.to_string(),
            sender: self.self_id.clone(),
            text: text.to_string(),
            ts,
            pending: true,
            reply_id: quote.map(|(id, _)| id.to_owned()),
            reply_text: quote.map(|(_, text)| text.to_owned()),
            ..Default::default()
        });
    }

    /// Shows an attachment or sticker in the chat while it is being sent.
    pub fn add_upload_echo(&mut self, thread: &str, tag: &str, text: &str, kind: &str, reference: &str) {
        self.add_local_echo(thread, tag, text, None);
        if let Some(m) = self.messages.get_mut(thread).and_then(|list| list.last_mut()) {
            m.media_kind = Some(kind.to_owned());
            m.media_ref = Some(reference.to_owned());
            m.upload = Some(Upload::default());
        }
    }

    fn upload_mut(&mut self, thread: &str, tag: &str) -> Option<&mut Upload> {
        let thread = self.canonical_thread(thread);
        self.messages.get_mut(&thread)?.iter_mut().find(|m| m.pending && m.id == tag)?.upload.as_mut()
    }

    /// Marks the upload as failed; false when `tag` is not an upload.
    pub fn fail_upload(&mut self, thread: &str, tag: &str, error: &str) -> bool {
        let Some(upload) = self.upload_mut(thread, tag) else { return false };
        upload.error = Some(error.to_owned());
        true
    }

    /// The helper is gone, so nothing still in flight will be confirmed.
    pub fn fail_all_uploads(&mut self, error: &str) {
        for m in self.messages.values_mut().flatten() {
            if let Some(upload) = m.upload.as_mut().filter(|u| u.error.is_none()) {
                upload.error = Some(error.to_owned());
            }
        }
    }

    pub fn remove_local_echo(&mut self, thread: &str, tag: &str) {
        let thread = self.canonical_thread(thread);
        if let Some(list) = self.messages.get_mut(&thread) {
            list.retain(|message| !message.pending || message.id != tag);
        }
    }

    pub fn display_name(&self, t: &Thread) -> String {
        if !t.name.is_empty() {
            return t.name.clone();
        }
        let key = t.contact.clone().unwrap_or_else(|| t.id.trim_start_matches("e:").to_string());
        self.contacts.get(&key).cloned().unwrap_or(key)
    }

    pub fn thread_contact_avatar(&self, t: &Thread) -> Option<&str> {
        if t.has_group_type() {
            return None;
        }
        let key = t.contact.as_deref().unwrap_or_else(|| t.id.trim_start_matches("e:"));
        self.avatars.get(key).map(String::as_str)
    }

    pub fn sender_name(&self, id: &str) -> String {
        if id == self.self_id {
            return crate::i18n::tr!("Bạn", "You").into();
        }
        self.contacts.get(id).cloned().unwrap_or_else(|| id.to_string())
    }

    pub fn expire_typing(&mut self, now: Instant) {
        self.typing.retain(|_, senders| {
            senders.retain(|_, deadline| *deadline > now);
            !senders.is_empty()
        });
    }

    pub fn typing_name<'a>(&'a self, thread: &'a Thread, id: &str) -> Option<&'a str> {
        self.contacts.get(id).map(String::as_str)
            .filter(|name| !name.trim().is_empty() && *name != id)
            .or_else(|| {
                self.participants.get(&thread.id)?.iter()
                    .find(|(contact, nickname)| contact == id && !nickname.trim().is_empty())
                    .map(|(_, nickname)| nickname.as_str())
            })
            .or_else(|| {
                let contact = thread.contact.as_deref().unwrap_or_else(|| thread.id.trim_start_matches("e:"));
                (!thread.is_group() && contact == id && !thread.name.trim().is_empty() && thread.name != id)
                    .then_some(thread.name.as_str())
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn merging_into_a_chat_not_open_yet_keeps_a_message_still_sending() {
        let mut store = Store::with_db(Some(Db::open_memory().unwrap()));
        store.ensure_loaded("1");
        store.apply(&json!({"type":"message","thread":"1","id":"stored","sender":"9","text":"old","ts":100}));
        store.add_local_echo("1", "tag", "new", None);
        store.merge_thread("1", "e:1");
        let texts: Vec<_> = store.messages["e:1"].iter().map(|m| m.text.as_str()).collect();
        assert_eq!(texts, ["old", "new"]);
        // asked again with every encrypted message: nothing left to move
        store.merge_thread("1", "e:1");
        assert_eq!(store.messages["e:1"].len(), 2);
    }

    #[test]
    fn trimming_history_keeps_the_active_chat_and_pending_sends() {
        let mut store = Store::with_db(Some(Db::open_memory().unwrap()));
        for thread in ["active", "closed", "sending"] {
            store.ensure_loaded(thread);
            store.apply(&json!({"type":"message","thread":thread,"id":thread,"sender":"9","text":"old","ts":100}));
        }
        store.add_local_echo("sending", "tag", "new", None);
        store.release_inactive_history(Some("active"));
        assert!(store.messages.contains_key("active"));
        assert!(!store.messages.contains_key("closed"));
        assert!(store.messages["sending"].iter().any(|m| m.pending));
        store.ensure_loaded("closed");
        assert_eq!(store.messages["closed"][0].text, "old");
    }

    #[test]
    fn attachments_show_at_once_with_progress_and_keep_their_error() {
        let mut store = Store::with_db(Some(Db::open_memory().unwrap()));
        store.self_id = "9".into();
        store.add_upload_echo("1", "a", "📷 Photo", "image", "a.png");
        store.add_upload_echo("1", "b", "📷 Photo", "image", "b.png");
        store.apply(&json!({"type":"sendProgress","thread":"1","clientTag":"a","progress":0.5}));
        assert_eq!(store.messages["1"][0].upload.as_ref().unwrap().progress, Some(0.5));

        store.apply(&json!({"type":"sendFailed","thread":"1","clientTag":"b","msg":"nope"}));
        assert_eq!(store.messages["1"][1].upload.as_ref().unwrap().error.as_deref(), Some("nope"));

        store.apply(&json!({"type":"sent","thread":"1","clientTag":"a","id":"real"}));
        let sent = &store.messages["1"][0];
        assert!(sent.id == "real" && !sent.pending && sent.upload.is_none());
        assert_eq!(sent.media_ref.as_deref(), Some("a.png"));
    }

    #[test]
    fn pending_replies_and_identical_sends_reconcile_by_id() {
        for thread in ["123", "e:123"] {
            let mut store = Store::with_db(Some(Db::open_memory().unwrap()));
            store.self_id = "9".into();
            store.add_local_echo(thread, "a", "OK", Some(("quoted", "Câu hỏi")));
            store.add_local_echo(thread, "b", "OK", None);
            assert_eq!(store.messages[thread][0].reply_text.as_deref(), Some("Câu hỏi"));
            assert!(store.messages[thread].iter().all(|m| m.pending));
            let ack = |tag, id| json!({"type":"sent","thread":thread,"clientTag":tag,"id":id});
            let echo = |id| json!({"type":"message","thread":thread,"id":id,"sender":"9","text":"OK","ts":1700000000000_i64});
            store.apply(&ack("b", "real-b"));
            store.apply(&echo("real-b"));
            store.apply(&echo("real-a"));
            store.apply(&ack("a", "real-a"));
            let rows = &store.messages[thread];
            assert_eq!(rows.len(), 2);
            assert!(rows.iter().all(|m| !m.pending && m.id.starts_with("real-")));
            assert_eq!(store.db.as_ref().unwrap().load_messages(thread, PAGE).len(), 2);
        }
    }

    #[test]
    fn typing_tracks_each_sender_across_thread_aliases() {
        let mut store = Store::default();
        store.self_id = "9".into();
        store.apply(&json!({ "type": "thread", "id": "123", "ttype": 2 }));
        store.apply(&json!({ "type": "participant", "thread": "123", "contact": "1", "nickname": "Mai" }));
        store.contacts.insert("2".into(), "Minh Anh".into());
        for id in ["1", "2", "9"] {
            store.apply(&json!({ "type": "typing", "thread": "123", "id": id, "composing": true }));
        }
        store.merge_thread("123", "e:123");
        let thread = &store.threads["e:123"];
        assert_eq!(store.typing["e:123"].len(), 2);
        assert_eq!(store.typing_name(thread, "1"), Some("Mai"));
        assert_eq!(store.typing_name(thread, "2"), Some("Minh Anh"));

        store.apply(&json!({ "type": "typing", "thread": "123", "id": "1", "composing": false }));
        assert!(store.typing["e:123"].contains_key("2"));
        assert!(!store.typing["e:123"].contains_key("1"));
        store.expire_typing(Instant::now() + TYPING_TIMEOUT);
        assert!(store.typing.is_empty());
    }

    #[test]
    fn repairs_cached_groups_with_a_stale_direct_contact() {
        let db = Db::open_memory().unwrap();
        db.save_thread(&Thread { id: "group".into(), ttype: 2, contact: Some("member".into()), ..Default::default() });
        let st = Store::with_db(Some(db));
        assert!(st.threads["group"].is_group());
        assert!(st.threads["group"].contact.is_none());
        assert!(st.db.as_ref().unwrap().load_threads()[0].contact.is_none());
    }

    #[test]
    fn group_metadata_wins_over_provisional_participant_and_merge() {
        let mut st = Store::default();
        st.apply(&json!({"type":"thread","id":"123","partial":true,"name":"Provisional","contact":"456"}));
        st.apply(&json!({"type":"thread","id":"e:123","partial":true,"ttype":16}));
        st.apply(&json!({"type":"participant","thread":"e:123","contact":"789"}));
        st.apply(&json!({"type":"thread","id":"e:123","folder":"inbox","ttype":0,"contact":"456"}));
        assert!(st.threads["e:123"].is_group());
        assert!(st.threads["e:123"].contact.is_none());

        st.apply(&json!({"type":"thread","id":"direct","ttype":1}));
        st.apply(&json!({"type":"participant","thread":"direct","contact":"456"}));
        assert!(!st.threads["direct"].is_group());
        assert_eq!(st.threads["direct"].contact.as_deref(), Some("456"));
    }

    #[test]
    fn restores_sticker_attachment_from_the_catalog() {
        let db = Db::open_memory().unwrap();
        let url = "https://cdn.example.invalid/sticker.png";
        db.save_sticker("123", url, 100.0);
        let mut st = Store::with_db(Some(db));
        st.apply(&json!({
            "type": "message", "id": "msg", "thread": "chat",
            "text": "💟 Sticker", "stickerId": "123", "ts": 100,
        }));
        let cached = st.db.as_ref().unwrap().load_message("chat", "msg").unwrap();
        assert_eq!(cached.media_kind.as_deref(), Some("sticker"));
        assert_eq!(cached.media_ref.as_deref(), Some(url));
    }

    #[test]
    fn inbox_follows_messages_from_another_device() {
        let mut st = Store::with_db(Some(Db::open_memory().unwrap()));
        st.self_id = "me".into();
        let now = chrono::Utc::now().timestamp_millis();
        st.apply(&json!({"type":"message","id":"first","thread":"123","sender":"me","text":"Sent today","ts":now}));
        assert_eq!(st.threads["123"].snippet, "Bạn: Sent today");
        st.apply(&json!({"type":"thread","id":"123","name":"A chat","lastActivity":now-1,"snippet":"Old preview","folder":"inbox"}));
        assert_eq!(st.threads["123"].snippet, "Bạn: Sent today");
        assert_eq!(st.threads["123"].name, "A chat");

        st.apply(&json!({"type":"thread","id":"e:456","partial":true,"contact":"456","lastActivity":now,"readUpTo":now-2000,"unread":true}));
        st.apply(&json!({"type":"message","id":"second","thread":"e:456","sender":"me","text":"Encrypted send","ts":now-500}));
        assert_eq!(st.threads["e:456"].last_activity, now as f64);
        assert_eq!(st.threads["e:456"].snippet, "Bạn: Encrypted send");
        assert!(!st.threads["e:456"].unread);
    }

    #[test]
    fn opens_cached_quote_by_id_after_reloading() {
        let db = Db::open_memory().unwrap();
        let mut st = Store::with_db(Some(db));
        st.apply(&json!({"type":"message","thread":"1","id":"original","text":"Same text","ts":1_000}));
        st.apply(&json!({"type":"message","thread":"1","id":"another","text":"Same text","ts":2_000}));
        st.apply(&json!({
            "type":"message","thread":"1","id":"reply","text":"Reply","ts":3_000,
            "replyToText":"Same text","replyToId":"original","replyToTs":1_000,
        }));
        let reply = st.db.as_ref().unwrap().load_message("1", "reply").unwrap();
        assert_eq!(reply.reply_ts, 1_000.0);
        assert_eq!(st.reveal_quoted_message("1", &reply).as_deref(), Some("original"));
        let legacy = Message { reply_id: None, ..reply };
        assert!(st.reveal_quoted_message("1", &legacy).is_none());
    }

    #[test]
    fn read_watermark_survives_stale_server_reload_and_1s_wa_timestamps() {
        let db = Db::open_memory().unwrap();
        let mut st = Store::with_db(Some(db));
        st.self_id = "999".into();

        // Incoming unread E2EE thread from Lightspeed (ms precision)
        st.apply(&json!({
            "type": "thread", "id": "e:100", "name": "Alice",
            "snippet": "hello", "lastActivity": 1700000005432.0,
            "unread": true, "readUpTo": 1700000000000.0, "folder": "inbox"
        }));
        assert!(st.threads["e:100"].unread);

        // User reads up to 1700000005000.0 (1-second truncated WhatsApp timestamp)
        st.apply(&json!({"type": "read", "thread": "e:100", "readUpTo": 1700000005000.0}));
        assert!(!st.threads["e:100"].unread, "999ms WA tolerance must clear unread");

        // Server re-sends stale unread=true with old readUpTo=1700000000000 on restart
        st.apply(&json!({
            "type": "thread", "id": "e:100", "name": "Alice",
            "snippet": "hello", "lastActivity": 1700000005432.0,
            "unread": true, "readUpTo": 1700000000000.0, "folder": "inbox"
        }));
        let t = &st.threads["e:100"];
        assert!(!t.unread, "already-read thread must stay read after restart");
        assert!(t.read_up_to > t.synced_read_up_to + 999.0, "must flag server watermark as needing re-sync");
    }

    #[test]
    fn split_plain_and_e2ee_threads_merge_without_losing_messages() {
        let db = Db::open_memory().unwrap();
        let mut st = Store::with_db(Some(db));
        st.self_id = "999".into();

        // Plain thread arrives before E2EE mapping is known
        st.apply(&json!({
            "type": "thread", "id": "100", "name": "Bob",
            "snippet": "old", "lastActivity": 1000.0, "unread": false, "folder": "inbox"
        }));
        st.apply(&json!({
            "type": "message", "id": "m1", "thread": "100", "sender": "100",
            "text": "from plain", "ts": 1000.0, "live": false
        }));

        // E2EE thread arrives and merges plain "100" -> "e:100"
        st.apply(&json!({
            "type": "thread", "id": "e:100", "name": "",
            "snippet": "encrypted", "lastActivity": 2000.0, "unread": true, "e2ee": true
        }));
        st.apply(&json!({
            "type": "message", "id": "m2", "thread": "e:100", "sender": "100",
            "text": "from e2ee", "ts": 2000.0, "live": true
        }));

        assert!(!st.threads.contains_key("100"));
        assert_eq!(st.threads["e:100"].name, "Bob");
        st.ensure_loaded("e:100");
        let ids: Vec<&str> = st.messages["e:100"].iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["m1", "m2"]);
    }

    #[test]
    fn cached_history_crosses_gaps_and_pages_through_timestamp_ties() {
        let db = Db::open_memory().unwrap();
        let mut st = Store::with_db(Some(db));
        let recent = chrono::Utc::now().timestamp_millis() as f64;
        for i in 0..2 * PAGE + 2 {
            st.apply(&json!({
                "type": "message",
                "id": format!("gallery#{i:04}"),
                "thread": "t1",
                "sender": "100",
                "ts": recent
            }));
        }
        st.apply(&json!({"type": "message", "id": "old", "thread": "t1", "ts": DAY_MS}));
        st.apply(&json!({"type": "message", "id": "older", "thread": "t1", "ts": 0.0}));
        st.apply(&json!({"type": "message", "id": "other-thread", "thread": "t2", "ts": 0.0}));
        st.ensure_loaded("t1");
        st.messages.get_mut("t1").unwrap().insert(0, Message {
            id: "pending".into(),
            pending: true,
            ..Default::default()
        });
        st.apply(&json!({"type": "historyPage", "thread": "t1", "hasMore": false, "older": false}));
        assert!(!st.history_done.contains("t1"));
        st.apply(&json!({"type": "historyPage", "thread": "t1", "hasMore": false, "older": true, "openSegment": true}));
        assert!(!st.history_done.contains("t1"));
        st.apply(&json!({"type": "historyPage", "thread": "t1", "hasMore": false, "older": true}));

        assert!(st.history_done.contains("t1"));
        assert_eq!(st.oldest_loaded_message("t1").unwrap().id, format!("gallery#{:04}", PAGE + 2));
        assert!(st.has_cached_earlier("t1"));
        assert_eq!(st.load_cached_earlier("t1"), PAGE);
        assert_eq!(st.oldest_loaded_message("t1").unwrap().id, "gallery#0002");
        assert!(st.has_cached_earlier("t1"));
        assert_eq!(st.load_cached_earlier("t1"), 4);
        assert!(!st.has_cached_earlier("t1"));
        assert_eq!(st.load_cached_earlier("t1"), 0);

        let ids: Vec<_> = st.messages["t1"].iter().filter(|m| !m.pending).map(|m| m.id.clone()).collect();
        let expected: Vec<_> = ["older".to_owned(), "old".to_owned()].into_iter()
            .chain((0..2 * PAGE + 2).map(|i| format!("gallery#{i:04}"))).collect();
        assert_eq!(ids, expected);
    }

    #[test]
    fn a_message_delivered_again_keeps_its_place() {
        let mut st = Store::with_db(Some(Db::open_memory().unwrap()));
        st.self_id = "me".into();
        st.apply(&json!({"type": "thread", "id": "e:1", "name": "A", "snippet": "", "lastActivity": 1.0, "unread": false, "e2ee": true}));
        st.ensure_loaded("e:1");
        st.apply(&json!({"type": "message", "id": "old", "thread": "e:1", "sender": "1", "text": "old", "ts": 1000.0, "live": true}));
        st.apply(&json!({"type": "message", "id": "new", "thread": "e:1", "sender": "1", "text": "new", "ts": 5000.0, "live": true}));
        st.notifications.clear();
        st.threads.get_mut("e:1").unwrap().read_up_to = 5000.0;
        st.apply(&json!({"type": "thread", "id": "e:1", "msgId": "old", "snippet": "old", "lastActivity": 9000.0, "unread": true, "e2ee": true}));
        assert_eq!(st.threads["e:1"].last_activity, 5000.0);
        assert!(!st.threads["e:1"].unread);
        st.apply(&json!({"type": "message", "id": "old", "thread": "e:1", "sender": "1", "text": "old", "ts": 9000.0, "live": true}));
        let ids: Vec<_> = st.messages["e:1"].iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["old", "new"]);
        assert_eq!(st.db.as_ref().unwrap().message_ts("old"), Some(1000.0));
        assert_eq!(st.threads["e:1"].snippet, "new");
        assert!(st.notifications.is_empty());
    }

    #[test]
    fn a_message_delivered_again_notifies_once_unless_it_was_a_placeholder() {
        let mut st = Store::with_db(Some(Db::open_memory().unwrap()));
        st.self_id = "me".into();
        let now = chrono::Utc::now().timestamp_millis() as f64;
        let msg = |id: &str, live: bool| json!({"type": "message", "id": id, "thread": "e:1", "sender": "1", "text": "hi", "ts": now, "live": live});
        st.apply(&msg("seen", true));
        st.apply(&msg("seen", true));
        assert_eq!(st.notifications.len(), 1);
        // the helper stores an undecryptable message without a toast, then the resent one is live
        st.apply(&msg("locked", false));
        st.apply(&msg("locked", true));
        assert_eq!(st.notifications.len(), 2);
    }

    #[test]
    fn opening_an_old_quote_leaves_no_gap_for_load_earlier() {
        let mut st = Store::with_db(Some(Db::open_memory().unwrap()));
        for i in 0..3 * PAGE {
            st.apply(&json!({"type": "message", "thread": "1", "id": format!("m{i:04}"), "text": "x", "ts": 1_000 * (i + 1)}));
        }
        st.ensure_loaded("1");
        let reply = Message { reply_id: Some("m0005".into()), ..Default::default() };
        assert_eq!(st.reveal_quoted_message("1", &reply).as_deref(), Some("m0005"));
        assert_eq!(st.oldest_loaded_message("1").unwrap().id, format!("m{:04}", 2 * PAGE));
        while st.has_cached_earlier("1") {
            st.load_cached_earlier("1");
        }
        assert_eq!(st.messages["1"].len(), 3 * PAGE);
        assert_eq!(st.oldest_loaded_message("1").unwrap().id, "m0000");
    }

    #[test]
    fn a_message_that_could_not_be_written_is_written_again() {
        let mut st = Store::with_db(Some(Db::open_memory().unwrap()));
        let db = |st: &Store, sql: &str| st.db.as_ref().unwrap().execute_batch(sql);
        let stored = |st: &Store, id: &str| st.db.as_ref().unwrap().message_ts(id).is_some();
        // the insert is refused
        db(&st, "CREATE TRIGGER full BEFORE INSERT ON messages BEGIN SELECT RAISE(FAIL, 'full'); END; BEGIN");
        st.apply(&json!({"type": "message", "thread": "1", "id": "a", "text": "x", "ts": 1_000}));
        assert!(!st.commit());
        assert!(!stored(&st, "a"));
        db(&st, "DROP TRIGGER full; BEGIN");
        assert!(st.commit());
        assert!(stored(&st, "a"));
        // the whole batch is lost with its transaction
        db(&st, "BEGIN");
        st.apply(&json!({"type": "message", "thread": "1", "id": "b", "text": "x", "ts": 2_000}));
        db(&st, "ROLLBACK");
        assert!(!st.commit());
        db(&st, "BEGIN");
        assert!(st.commit());
        assert!(stored(&st, "b"));
        assert!(st.unsaved.is_empty());
        assert!(st.retry_save().is_none());
    }

    #[test]
    fn a_retried_write_keeps_what_happened_to_the_message_meanwhile() {
        let mut st = Store::with_db(Some(Db::open_memory().unwrap()));
        let db = |st: &Store, sql: &str| st.db.as_ref().unwrap().execute_batch(sql);
        db(&st, "BEGIN");
        for id in ["edited", "unsent", "unsent#1", "gone"] {
            let thread = if id == "gone" { "2" } else { "1" };
            st.apply(&json!({"type": "message", "thread": thread, "id": id, "sender": "7", "text": "before", "ts": 1_000}));
        }
        db(&st, "ROLLBACK");
        assert!(!st.commit());
        // the disk is still full when these arrive
        st.apply(&json!({"type": "edit", "id": "edited", "text": "after"}));
        st.apply(&json!({"type": "delete", "id": "unsent"}));
        st.apply(&json!({"type": "deleteThread", "thread": "2"}));
        st.merge_thread("1", "e:1");
        // no further event from the helper is needed
        assert_eq!(st.retry_save(), Some(true));
        let rows = st.db.as_ref().unwrap().load_messages("e:1", 10);
        let text = |id: &str| rows.iter().find(|m| m.id == id).map(|m| (m.text.as_str(), m.system));
        assert_eq!(text("edited"), Some(("after", false)));
        assert!(text("unsent").is_some_and(|(text, system)| text != "before" && system));
        assert_eq!(rows.len(), 2);
        assert!(st.db.as_ref().unwrap().message_ts("gone").is_none());
    }

    #[test]
    fn multipart_delete_removes_all_gallery_parts() {
        let mut st = Store::with_db(Some(Db::open_memory().unwrap()));
        st.ensure_loaded("t1");
        st.apply(&json!({"type": "thread", "id": "t1", "name": "T", "snippet": "old", "lastActivity": 1.0, "unread": false, "folder": "inbox"}));
        st.apply(&json!({"type": "message", "id": "gal", "thread": "t1", "sender": "100", "text": "📷 Photo", "ts": 6000.0}));
        st.apply(&json!({"type": "message", "id": "gal#1", "thread": "t1", "sender": "100", "text": "📷 Photo", "ts": 6000.001}));
        st.apply(&json!({"type": "delete", "id": "gal"}));
        assert!(!st.messages["t1"].iter().any(|m| m.id.starts_with("gal#")));
        let gone = st.messages["t1"].iter().find(|m| m.id == "gal").unwrap();
        assert!(gone.system && gone.media_kind.is_none() && gone.text != "📷 Photo");
        assert_eq!(st.threads["t1"].snippet, gone.text, "the preview shows the deleted line, not the unsent text");
        assert_eq!(st.db.as_ref().unwrap().load_messages("t1", 1)[0].text, gone.text);
    }

    #[test]
    fn messenger_confirms_mute_and_remote_unmute_after_restart() {
        let mut store = Store::with_db(Some(Db::open_memory().unwrap()));
        store.apply(&json!({"type":"thread", "id":"123", "ttype":2, "name":"Group"}));
        store.request_mute("123".into(), true);
        store.apply(&json!({"type":"thread", "id":"123", "folder":"inbox", "muted":false}));
        assert!(!store.threads["123"].muted);
        assert!(store.pending_mutes.contains_key("123"));
        store.apply(&json!({"type":"thread", "id":"e:123", "partial":true, "muted":true}));
        assert!(store.pending_mutes.is_empty());
        let mut store = Store::with_db(store.db.take());
        store.self_id = "self".into();
        assert!(store.threads["e:123"].muted);
        // old messages never notify
        let now = chrono::Utc::now().timestamp_millis();
        let message = |id, ts: i64| json!({"type":"message", "id":id, "thread":"e:123",
            "sender":"other", "text":"hello", "ts":ts, "live":true});
        store.apply(&message("silent", now));
        assert!(store.notifications.is_empty());
        store.apply(&json!({"type":"thread", "id":"e:123", "partial":true, "muted":false}));
        store.apply(&message("visible", now + 2000));
        assert_eq!(store.notifications.len(), 1);
        assert!(!Store::with_db(store.db.take()).threads["e:123"].muted);
    }

    #[test]
    fn rejected_or_unconfirmed_mute_keeps_server_state() {
        let mut store = Store::with_db(None);
        store.apply(&json!({"type":"thread", "id":"123", "muted":true}));
        store.request_mute("123".into(), false);
        store.apply(&json!({"type":"muteFailed", "thread":"123", "muted":false}));
        assert!(store.threads["123"].muted);
        assert!(store.pending_mutes.is_empty());
        assert!(store.mute_error.is_some());
        store.request_mute("123".into(), false);
        store.expire_mutes(Instant::now() + Duration::from_secs(31));
        assert!(store.threads["123"].muted);
        assert!(store.pending_mutes.is_empty());
        assert!(store.mute_error.is_some());
        store.apply(&json!({"type":"thread", "id":"123", "muted":false}));
        assert!(!store.threads["123"].muted);
        assert!(store.mute_error.is_none());
    }

    #[test]
    fn notifications_include_live_attachments_and_respect_mute() {
        let mut store = Store::with_db(None);
        store.self_id = "self".into();
        store.apply(&json!({ "type": "thread", "id": "chat", "name": "Chat" }));
        store.apply(&json!({ "type": "thread", "id": "muted", "name": "Muted", "muted": true }));

        let now = chrono::Utc::now().timestamp_millis() as f64;
        for (id, thread, sender, live) in [
            ("attachment", "chat", "other", true),
            ("history", "chat", "other", false),
            ("own", "chat", "self", true),
            ("silenced", "muted", "other", true),
        ] {
            store.apply(&json!({
                "type": "message", "id": id, "thread": thread, "sender": sender,
                "text": "", "ts": now, "live": live
            }));
        }
        // replayed backlog: flagged live, but an hour old
        store.apply(&json!({
            "type": "message", "id": "replayed", "thread": "chat", "sender": "other",
            "text": "old", "ts": now - 3_600_000.0, "live": true
        }));

        assert_eq!(store.notifications.len(), 1);
        let (thread, title, preview) = &store.notifications[0];
        assert_eq!(thread, "chat");
        assert_eq!(title, "Chat");
        assert!(!preview.is_empty());
    }
}
