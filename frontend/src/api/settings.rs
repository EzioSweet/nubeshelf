//! The settings page's API and the pure rules that decide what a save sends.
//!
//! The transport half is two calls. The interesting half is [`build_settings_payload`], and it
//! is interesting because of one backend rule: every text field of `PUT /api/settings` is an
//! `Option<String>`, and for the fields that matter most an absent **or empty** value means
//! "keep what is stored". So the payload omits blank fields instead of submitting them empty.
//!
//! `publicAccess` is the one field that is not a string: absence still means keep, but `false`
//! is a real value, so it is diffed against the stored view like every other field.
//!
//! Nothing here touches the DOM, so the rules are worth testing without one: blank omitted,
//! blank secret never submitted, unknown mode refused, an unchanged field not written.

use serde::Serialize;

use crate::types::{SettingsView, StreamMode};

use super::client::{ApiError, Method, json_body, request};

/// The eleven writable fields of `PUT /api/settings`, in the order the backend declares them.
/// `sitePassword` is deliberately absent: `SettingsBody` has no such key.
pub const SETTINGS_FIELDS: [&str; 11] = [
    "siteTitle",
    "siteLogo",
    "rootPath",
    "publicAccess",
    "streamMode",
    "tenant",
    "clientId",
    "clientSecret",
    "redirectUri",
    "protectedFolders",
    "folderPassword",
];

/// The four fields whose stored values decide whether a save forces re-authorization, in the
/// order the backend compares them.
pub const CREDENTIAL_FIELDS: [&str; 4] = ["tenant", "clientId", "clientSecret", "redirectUri"];

/// One of the four credential fields, named the way the page's warning names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialField {
    Tenant,
    ClientId,
    ClientSecret,
    RedirectUri,
}

impl CredentialField {
    /// The wire (camelCase) name of this field.
    pub fn as_str(self) -> &'static str {
        match self {
            CredentialField::Tenant => "tenant",
            CredentialField::ClientId => "clientId",
            CredentialField::ClientSecret => "clientSecret",
            CredentialField::RedirectUri => "redirectUri",
        }
    }
}

/// The body of `PUT /api/settings`: every key optional, and *omission* is what means "keep".
///
/// `skip_serializing_if` is the whole rule: an omitted field never reaches the server, while an
/// empty string would — and the backend treats `""` three different ways depending on the field
/// (keep for `tenant`/`clientSecret`, write literally for `siteTitle`/`siteLogo`/`redirectUri`,
/// reject for a blank `clientId` or an unknown `streamMode`). Omitting every blank field
/// sidesteps all three. `publicAccess` is present only when the switch moved, and its `false`
/// is a value rather than a blank.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site_logo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_access: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tenant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redirect_uri: Option<String>,
    /// Present only when the textarea's lines differ from the stored list; `Some(vec![])`
    /// clears protection, `None` keeps it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protected_folders: Option<Vec<String>>,
    /// Present only when a new folder password was typed; blank means keep.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder_password: Option<String>,
}

impl SettingsPayload {
    /// Whether nothing would be written — the form still matches the stored view.
    pub fn is_empty(&self) -> bool {
        self.site_title.is_none()
            && self.site_logo.is_none()
            && self.root_path.is_none()
            && self.public_access.is_none()
            && self.stream_mode.is_none()
            && self.tenant.is_none()
            && self.client_id.is_none()
            && self.client_secret.is_none()
            && self.redirect_uri.is_none()
            && self.protected_folders.is_none()
            && self.folder_password.is_none()
    }
}

/// The page's form state: one string per input, the switch as a boolean, the mode as free text.
///
/// `stream_mode` is a `String`, not a [`StreamMode`], so a stale or hand-built form is a loud
/// failure in [`build_settings_payload`] rather than a silent cast.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SettingsForm {
    pub site_title: String,
    pub site_logo: String,
    pub root_path: String,
    /// The switch itself, not a tri-state: the page has no "unchanged" position to offer.
    pub public_access: bool,
    pub stream_mode: String,
    pub tenant: String,
    pub client_id: String,
    /// Blank means "keep the stored secret"; the secret itself is never on the wire.
    pub client_secret: String,
    pub redirect_uri: String,
    /// The protected-folder list as the owner typed it: one virtual path per line.
    pub protected_folders_text: String,
    /// Blank means "keep the stored folder password", like `client_secret`.
    pub folder_password: String,
}

/// True when a field carries nothing the backend would treat as a value.
///
/// Whitespace counts as blank, and that is a deliberate difference from the backend: it filters
/// on `is_empty()`, so a submitted `"   "` *is* stored — as the client secret. Padding on a
/// value that has one is not blank: `" pw "` is a secret whose spaces are real.
pub fn is_blank(value: &str) -> bool {
    value.trim().is_empty()
}

/// True for a mode the backend's `StreamMode::parse` accepts.
pub fn is_known_mode(value: &str) -> bool {
    matches!(value, "redirect" | "proxy")
}

fn stream_mode_wire(mode: StreamMode) -> &'static str {
    match mode {
        StreamMode::Redirect => "redirect",
        StreamMode::Proxy => "proxy",
    }
}

/// The payload for this form: only what the owner actually wrote or flipped.
///
/// `view` is the stored state the form was prefilled from, and it is what makes "wrote" mean
/// anything — the page opens with five of its six text fields already filled:
///
/// 1. A blank field is **omitted**, not sent empty.
/// 2. A blank `clientSecret` is never submitted — the ordinary "edit the title, save" path.
/// 3. An unknown `stream_mode` is refused here rather than at the server (which answers 400
///    and rejects the whole save). This function's signature is infallible, so refusal is a
///    panic — the Rust spelling of the old client's thrown error.
/// 4. **A field whose value equals the stored one is omitted.** Submitting an untouched field
///    is not free: `PUT /api/settings` validates what it receives, so an untouched `http`
///    callback stored by the wizard would fail a save of the site title. Trimmed comparison
///    for the identifiers the backend compares (`tenant`, `clientId`, `redirectUri`); the
///    title, logo and secret are opaque text and go verbatim.
///
/// `publicAccess` follows the same diff rule with a boolean comparison: `false` is a value.
pub fn build_settings_payload(form: &SettingsForm, view: &SettingsView) -> SettingsPayload {
    let mut payload = SettingsPayload::default();

    if !is_blank(&form.site_title) && form.site_title != view.site_title {
        payload.site_title = Some(form.site_title.clone());
    }
    if !is_blank(&form.site_logo) && form.site_logo != view.site_logo {
        payload.site_logo = Some(form.site_logo.clone());
    }
    let root = form.root_path.trim();
    let root = if root.is_empty() { "/" } else { root };
    if root != view.root_path.trim() {
        payload.root_path = Some(root.to_string());
    }
    if form.public_access != view.public_access {
        payload.public_access = Some(form.public_access);
    }
    if !is_blank(&form.stream_mode) {
        if !is_known_mode(&form.stream_mode) {
            panic!(
                "streamMode 只能是 redirect 或 proxy，收到的是 {:?}",
                form.stream_mode
            );
        }
        if form.stream_mode != stream_mode_wire(view.stream_mode) {
            payload.stream_mode = Some(form.stream_mode.clone());
        }
    }
    if !is_blank(&form.tenant) && form.tenant.trim() != view.tenant {
        payload.tenant = Some(form.tenant.trim().to_string());
    }
    if !is_blank(&form.client_id) && form.client_id.trim() != view.client_id {
        payload.client_id = Some(form.client_id.trim().to_string());
    }
    if !is_blank(&form.client_secret) {
        payload.client_secret = Some(form.client_secret.clone());
    }
    if !is_blank(&form.redirect_uri) && form.redirect_uri.trim() != view.redirect_uri {
        payload.redirect_uri = Some(form.redirect_uri.trim().to_string());
    }
    // One folder per line: trim each line, drop blank ones, and compare against the stored
    // (already server-normalized) list verbatim. A difference in spelling only (case, trailing
    // slash) is therefore submitted once and normalized away server-side; an untouched textarea
    // — rebuilt line-by-line from the view — compares equal and is omitted.
    let protected_folders: Vec<String> = form
        .protected_folders_text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    if protected_folders != view.protected_folders {
        payload.protected_folders = Some(protected_folders);
    }
    // A typed folder password goes verbatim (its spaces are real), like the client secret; a
    // blank one is never submitted.
    if !is_blank(&form.folder_password) {
        payload.folder_password = Some(form.folder_password.clone());
    }
    payload
}

/// The form as it opens: the stored view, minus what the server cannot show.
///
/// The client secret starts blank whatever is stored — it is only on the wire through
/// `hasClientSecret` — which is exactly why blank has to mean "keep". `publicAccess` is copied
/// across as-is, and a stored `redirectUri` (even an `http` one the settings endpoint would
/// reject) stays as stored, so [`build_settings_payload`] can omit it again unless edited.
pub fn settings_form_from_view(view: &SettingsView) -> SettingsForm {
    SettingsForm {
        site_title: view.site_title.clone(),
        site_logo: view.site_logo.clone(),
        root_path: view.root_path.clone(),
        public_access: view.public_access,
        stream_mode: stream_mode_wire(view.stream_mode).to_string(),
        tenant: view.tenant.clone(),
        client_id: view.client_id.clone(),
        client_secret: String::new(),
        redirect_uri: view.redirect_uri.clone(),
        protected_folders_text: view.protected_folders.join("\n"),
        folder_password: String::new(),
    }
}

/// Which credentials this form would actually change, in the order the backend compares them.
///
/// `PUT /api/settings` deletes the refresh token when the stored tenant, client id, secret or
/// callback differs after the write, so the page warns before saving when this is non-empty.
/// The comparison is against what the payload will do: a blank field keeps its stored value,
/// and so does a field that still holds it. The secret cannot be compared (never sent down),
/// so any typed secret counts — a needless warning beats a surprise logout. `publicAccess` is
/// deliberately not one of the four.
pub fn credential_changes(form: &SettingsForm, view: &SettingsView) -> Vec<CredentialField> {
    let mut changed = Vec::new();
    let tenant = form.tenant.trim();
    if !tenant.is_empty() && tenant != view.tenant {
        changed.push(CredentialField::Tenant);
    }
    let client_id = form.client_id.trim();
    if !client_id.is_empty() && client_id != view.client_id {
        changed.push(CredentialField::ClientId);
    }
    if !is_blank(&form.client_secret) {
        changed.push(CredentialField::ClientSecret);
    }
    let redirect_uri = form.redirect_uri.trim();
    if !redirect_uri.is_empty() && redirect_uri != view.redirect_uri {
        changed.push(CredentialField::RedirectUri);
    }
    changed
}

/// `GET /api/settings`: the stored settings, with the secret reduced to `hasClientSecret`.
/// Requires an admin session (401 `unauthorized` otherwise).
pub async fn get_settings() -> Result<SettingsView, ApiError> {
    request(Method::Get, "/api/settings", None).await
}

/// `PUT /api/settings`: writes what the payload carries and keeps the rest; returns the new view.
/// A rejected body changes nothing at all — the backend validates before it writes.
pub async fn put_settings(payload: &SettingsPayload) -> Result<SettingsView, ApiError> {
    let body = json_body(payload)?;
    request(Method::Put, "/api/settings", Some(body)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A form filled with nothing but blanks — the state a save must turn into an empty body.
    fn blank_form() -> SettingsForm {
        let mut form = SettingsForm::default();
        // `SettingsForm::default()` gives an empty root, which is not neutral: blank
        // means "back to /", so the neutral blank form carries "/" explicitly.
        form.root_path = "/".into();
        form
    }

    /// A stored view as `GET /api/settings` answers it: configured, secret held but never echoed.
    /// `publicAccess: false` throughout, so "no edits" really is an empty payload.
    fn stored() -> SettingsView {
        SettingsView {
            site_title: "我的网盘".to_string(),
            site_logo: String::new(),
            root_path: "/".into(),
            public_access: false,
            stream_mode: StreamMode::Redirect,
            tenant: "organizations".to_string(),
            client_id: "client-id".to_string(),
            has_client_secret: true,
            redirect_uri: String::new(),
            protected_folders: Vec::new(),
            has_folder_password: false,
        }
    }

    fn payload_json(payload: &SettingsPayload) -> serde_json::Value {
        serde_json::to_value(payload).unwrap()
    }

    #[test]
    fn is_blank_and_is_known_mode() {
        assert!(is_blank(""));
        assert!(is_blank(" "));
        assert!(is_blank("\t\n  \r"));
        assert!(!is_blank(" pw "));
        assert!(is_known_mode("redirect"));
        assert!(is_known_mode("proxy"));
        assert!(!is_known_mode(""));
        assert!(!is_known_mode("Proxy"));
        assert!(!is_known_mode("redirect "));
    }

    #[test]
    fn blank_and_unchanged_forms_produce_an_empty_payload() {
        // No change at all: the whole payload is empty, on the wire as `{}`.
        let payload = build_settings_payload(&blank_form(), &stored());
        assert!(payload.is_empty());
        assert_eq!(payload, SettingsPayload::default());
        assert_eq!(serde_json::to_string(&payload).unwrap(), "{}");
        let view = stored();
        assert!(build_settings_payload(&settings_form_from_view(&view), &view).is_empty());
    }

    #[test]
    fn blank_means_keep_and_padding_belongs_to_a_value() {
        // Whitespace-only fields are omitted; a padded title goes verbatim.
        let mut form = blank_form();
        form.client_secret = "   ".to_string();
        form.site_title = " 相册 ".to_string();
        let payload = build_settings_payload(&form, &stored());
        assert_eq!(
            payload_json(&payload),
            serde_json::json!({ "siteTitle": " 相册 " })
        );
        // A typed secret is submitted verbatim, spaces included; a blank one never is.
        let mut form = blank_form();
        form.client_secret = " s3cret ".to_string();
        assert_eq!(
            build_settings_payload(&form, &stored())
                .client_secret
                .as_deref(),
            Some(" s3cret ")
        );
        let mut form = blank_form();
        form.site_title = "   ".to_string();
        assert!(build_settings_payload(&form, &stored()).is_empty());
    }

    #[test]
    fn identifiers_are_trimmed_and_opaque_text_is_not() {
        let mut form = blank_form();
        form.tenant = " contoso.onmicrosoft.com ".to_string();
        form.client_id = " cid ".to_string();
        form.redirect_uri = " https://x/api/auth/callback ".to_string();
        form.site_logo = " 🗂️ ".to_string();
        let payload = build_settings_payload(&form, &stored());
        assert_eq!(
            payload_json(&payload),
            serde_json::json!({
                "tenant": "contoso.onmicrosoft.com",
                "clientId": "cid",
                "redirectUri": "https://x/api/auth/callback",
                "siteLogo": " 🗂️ ",
            })
        );
    }

    #[test]
    fn stream_mode_diff_and_refusal() {
        let mut form = blank_form();
        form.stream_mode = "proxy".to_string();
        assert_eq!(
            build_settings_payload(&form, &stored())
                .stream_mode
                .as_deref(),
            Some("proxy")
        );
        // Blank is omitted (keep), and the stored mode unchanged is omitted too.
        assert!(
            build_settings_payload(&blank_form(), &stored())
                .stream_mode
                .is_none()
        );
        let view = SettingsView {
            stream_mode: StreamMode::Proxy,
            ..stored()
        };
        let mut form = blank_form();
        form.stream_mode = "redirect".to_string();
        assert_eq!(
            build_settings_payload(&form, &view).stream_mode.as_deref(),
            Some("redirect")
        );
        let mut form = blank_form();
        form.stream_mode = "proxy".to_string();
        assert!(build_settings_payload(&form, &view).stream_mode.is_none());
    }

    #[test]
    #[should_panic(expected = "streamMode")]
    fn unknown_stream_mode_is_refused() {
        let mut form = blank_form();
        form.stream_mode = "transcode".to_string();
        let _ = build_settings_payload(&form, &stored());
    }

    #[test]
    fn public_access_is_a_bool_diff_not_a_blank_check() {
        // Closing an open site: `false` must reach the server as a JSON boolean.
        let open = SettingsView {
            public_access: true,
            ..stored()
        };
        let mut form = settings_form_from_view(&open);
        assert!(build_settings_payload(&form, &open).public_access.is_none());
        form.public_access = false;
        let payload = build_settings_payload(&form, &open);
        assert_eq!(
            payload_json(&payload),
            serde_json::json!({ "publicAccess": false })
        );
        assert_eq!(
            serde_json::to_string(&payload).unwrap(),
            r#"{"publicAccess":false}"#
        );
        // Re-opening a closed site is equally a real write.
        let mut form = settings_form_from_view(&stored());
        form.public_access = true;
        assert_eq!(
            build_settings_payload(&form, &stored()).public_access,
            Some(true)
        );
    }

    #[test]
    fn unchanged_fields_are_not_writes() {
        // The http callback the wizard stored would fail PUT validation if re-sent; a
        // title-only save must not send it — but a rewritten one still goes.
        let view = SettingsView {
            redirect_uri: "http://127.0.0.1:8080/api/auth/callback".to_string(),
            ..stored()
        };
        let mut form = settings_form_from_view(&view);
        form.site_title = "新标题".to_string();
        let payload = build_settings_payload(&form, &view);
        assert_eq!(
            payload_json(&payload),
            serde_json::json!({ "siteTitle": "新标题" })
        );
        form.redirect_uri = "https://new.example/cb".to_string();
        assert_eq!(
            build_settings_payload(&form, &view).redirect_uri.as_deref(),
            Some("https://new.example/cb")
        );
        // Whitespace the payload would trim away is still the same value.
        let view = stored();
        let mut form = settings_form_from_view(&view);
        form.client_id = "  client-id  ".to_string();
        assert!(build_settings_payload(&form, &view).is_empty());
        // Clearing the title is a keep, not a rename to nothing.
        let mut form = settings_form_from_view(&view);
        form.site_title = String::new();
        assert!(build_settings_payload(&form, &view).is_empty());
    }

    #[test]
    fn every_field_round_trips_by_its_wire_name() {
        let mut form = blank_form();
        form.site_title = "t".to_string();
        form.site_logo = "🗂️".to_string();
        form.public_access = true;
        form.stream_mode = "proxy".to_string();
        form.tenant = "consumers".to_string();
        form.client_id = "cid".to_string();
        form.client_secret = "sec".to_string();
        form.redirect_uri = "https://x/api/auth/callback".to_string();
        form.root_path = "/photos".to_string();
        form.protected_folders_text = "/photos\n/secret".to_string();
        form.folder_password = "pw".to_string();
        let payload = build_settings_payload(&form, &stored());
        let value = payload_json(&payload);
        let mut keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        let mut expected = SETTINGS_FIELDS.to_vec();
        expected.sort_unstable();
        assert_eq!(keys, expected);
    }

    #[test]
    fn settings_form_from_view_prefills_except_the_secret() {
        let view = SettingsView {
            site_logo: "🗂️".to_string(),
            redirect_uri: "https://x/api/auth/callback".to_string(),
            ..stored()
        };
        let form = settings_form_from_view(&view);
        assert_eq!(
            form,
            SettingsForm {
                site_title: "我的网盘".to_string(),
                site_logo: "🗂️".to_string(),
                root_path: "/".into(),
                public_access: false,
                stream_mode: "redirect".to_string(),
                tenant: "organizations".to_string(),
                client_id: "client-id".to_string(),
                client_secret: String::new(),
                redirect_uri: "https://x/api/auth/callback".to_string(),
                protected_folders_text: String::new(),
                folder_password: String::new(),
            }
        );
        // The switch is carried, not assumed; an empty stored callback stays blank rather
        // than being invented (submitting a derived one would count as a credential change).
        let open = SettingsView {
            public_access: true,
            stream_mode: StreamMode::Proxy,
            ..stored()
        };
        let form = settings_form_from_view(&open);
        assert!(form.public_access);
        assert_eq!(form.stream_mode, "proxy");
        assert_eq!(form.redirect_uri, "");
        assert_eq!(form.client_secret, "");
    }

    #[test]
    fn root_path_clearing_sends_slash_and_unchanged_root_is_omitted() {
        let view = SettingsView {
            root_path: "/photos".into(),
            ..stored()
        };
        // 不动 → 省略
        let form = settings_form_from_view(&view);
        assert!(build_settings_payload(&form, &view).root_path.is_none());
        // 清空 → 发送 "/"（改回全盘）
        let mut form = settings_form_from_view(&view);
        form.root_path = String::new();
        assert_eq!(
            build_settings_payload(&form, &view).root_path.as_deref(),
            Some("/")
        );
        // 视图本就是 "/" 时清空 → 归一后相同，省略
        let root_view = stored();
        let mut form = settings_form_from_view(&root_view);
        form.root_path = String::new();
        assert!(
            build_settings_payload(&form, &root_view)
                .root_path
                .is_none()
        );
        // 改成别的值 → 发送 trim 后的原样
        let mut form = settings_form_from_view(&root_view);
        form.root_path = " /Media ".into();
        assert_eq!(
            build_settings_payload(&form, &root_view)
                .root_path
                .as_deref(),
            Some("/Media")
        );
    }

    #[test]
    fn protected_folders_text_is_parsed_trimmed_and_diffed() {
        let view = SettingsView {
            protected_folders: vec!["/a".to_string(), "/b".to_string()],
            has_folder_password: true,
            ..stored()
        };
        // Untouched: the rebuilt textarea parses back to exactly the stored list.
        let form = settings_form_from_view(&view);
        assert_eq!(form.protected_folders_text, "/a\n/b");
        assert!(
            build_settings_payload(&form, &view)
                .protected_folders
                .is_none()
        );
        // Lines are trimmed and blank lines dropped before comparing and sending.
        let mut form = settings_form_from_view(&view);
        form.protected_folders_text = "  /a  \n\n/b\n/c\n".to_string();
        assert_eq!(
            build_settings_payload(&form, &view).protected_folders,
            Some(vec!["/a".to_string(), "/b".to_string(), "/c".to_string()])
        );
        // Clearing the textarea clears the list — that is a real write, not a keep.
        let mut form = settings_form_from_view(&view);
        form.protected_folders_text = "\n  \n".to_string();
        assert_eq!(
            build_settings_payload(&form, &view).protected_folders,
            Some(Vec::new())
        );
        // Against an empty stored list, an untouched (empty) textarea submits nothing.
        assert!(
            build_settings_payload(&blank_form(), &stored())
                .protected_folders
                .is_none()
        );
    }

    #[test]
    fn folder_password_blank_keeps_and_typed_goes_verbatim() {
        for blank in ["", "   "] {
            let mut form = blank_form();
            form.folder_password = blank.to_string();
            assert!(
                build_settings_payload(&form, &stored())
                    .folder_password
                    .is_none(),
                "blank {blank:?} must keep"
            );
        }
        let mut form = blank_form();
        form.folder_password = " pw ".to_string();
        assert_eq!(
            build_settings_payload(&form, &stored())
                .folder_password
                .as_deref(),
            Some(" pw ")
        );
    }

    #[test]
    fn credential_changes_names_only_what_would_change() {
        let view = stored();
        assert!(credential_changes(&settings_form_from_view(&view), &view).is_empty());
        // Blank secret / blank fields keep: no change.
        let mut form = blank_form();
        form.client_id = "client-id".to_string();
        form.tenant = "organizations".to_string();
        assert!(credential_changes(&form, &view).is_empty());
        // Each of the four fields, named in backend order.
        let mut form = settings_form_from_view(&view);
        form.tenant = "consumers".to_string();
        assert_eq!(credential_changes(&form, &view), [CredentialField::Tenant]);
        form.client_id = "other".to_string();
        form.client_secret = "new".to_string();
        form.redirect_uri = "https://new.example/api/auth/callback".to_string();
        assert_eq!(
            credential_changes(&form, &view),
            [
                CredentialField::Tenant,
                CredentialField::ClientId,
                CredentialField::ClientSecret,
                CredentialField::RedirectUri,
            ]
        );
        assert_eq!(
            credential_changes(&form, &view)
                .iter()
                .map(|field| field.as_str())
                .collect::<Vec<_>>(),
            CREDENTIAL_FIELDS.to_vec()
        );
        // Whitespace the payload would trim away is not a change, and neither is the switch.
        let mut form = settings_form_from_view(&view);
        form.client_id = "  client-id  ".to_string();
        let open = SettingsView {
            public_access: true,
            ..stored()
        };
        let mut switched = settings_form_from_view(&open);
        switched.public_access = false;
        assert!(credential_changes(&form, &view).is_empty());
        assert!(credential_changes(&switched, &open).is_empty());
        // Changing the root folder is not a credential change either.
        let mut rooted = settings_form_from_view(&view);
        rooted.root_path = "/photos".to_string();
        assert!(credential_changes(&rooted, &view).is_empty());
        // A blanked callback keeps the stored one: no change, no re-auth.
        let view = SettingsView {
            redirect_uri: "https://old.example/api/auth/callback".to_string(),
            ..stored()
        };
        let mut form = settings_form_from_view(&view);
        form.redirect_uri = String::new();
        assert!(credential_changes(&form, &view).is_empty());
    }

    #[test]
    fn credential_changes_agrees_with_the_payload() {
        // Every field it names is submitted, and nothing else is: the warning is complete.
        let view = stored();
        let mut form = settings_form_from_view(&view);
        form.tenant = "consumers".to_string();
        form.client_id = "other".to_string();
        form.client_secret = "new".to_string();
        form.redirect_uri = "https://new.example/api/auth/callback".to_string();
        let changed = credential_changes(&form, &view);
        let payload = payload_json(&build_settings_payload(&form, &view));
        let object = payload.as_object().unwrap();
        for field in &changed {
            assert!(
                object.contains_key(field.as_str()),
                "{field:?} named but not submitted"
            );
        }
        assert_eq!(object.len(), changed.len());
    }
}
