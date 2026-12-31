use std::ops::Range;

use gpui::{
    App, AppContext as _, Context, Entity, FontWeight, HighlightStyle, SharedString, StyledText,
    Window, div, prelude::*, px,
};
use pulse_core::{Access, Bucket, Change, EVERY_FILE, Location, Provider};
use pulse_design::*;
use pulse_engine::Command;

use super::{Connect, Files, Mode, load_for};
use crate::{
    Go, Screen,
    model::Listing,
    ui::{long_path, short_path, stack},
};

const NAMES: f32 = 150.;
const UNDER_NAME: f32 = 24.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Choice {
    #[default]
    Computer,
    Profile,
    Key,
    KeyFile,
    Public,
}

pub(super) fn choices(provider: Provider) -> &'static [Choice] {
    match provider {
        Provider::S3 => &[
            Choice::Computer,
            Choice::Profile,
            Choice::Key,
            Choice::Public,
        ],
        Provider::Gcs => &[Choice::Computer, Choice::KeyFile, Choice::Public],
        Provider::Azure => &[Choice::Computer, Choice::Key, Choice::Public],
    }
}

fn choice_name(choice: Choice, provider: Provider) -> &'static str {
    match choice {
        Choice::Computer => "This computer",
        Choice::Profile => "AWS profile",
        Choice::Key if provider == Provider::Azure => "Account key",
        Choice::Key => "Access key",
        Choice::KeyFile => "Key file",
        Choice::Public => "No sign-in",
    }
}

fn choice_note(choice: Choice, provider: Provider, own: bool) -> &'static str {
    match (choice, provider) {
        (Choice::Computer, Provider::S3) if own => {
            "Your AWS sign-in here is used with that service"
        }
        (Choice::Computer, Provider::S3) => "The AWS sign-in set up here, single sign-on too",
        (Choice::Computer, Provider::Gcs) => "The Google sign-in set up here with gcloud",
        (Choice::Computer, Provider::Azure) => "The sign-in from az login on this computer",
        (Choice::Profile, _) => "One from ~/.aws/config or ~/.aws/credentials",
        (Choice::Key, Provider::Azure) => {
            "Asks for the key or SAS token, then keeps it in your keychain"
        }
        (Choice::Key, _) => "Asks for the secret key, then keeps it in your keychain",
        (Choice::KeyFile, _) => "A service account’s key in JSON",
        (Choice::Public, Provider::Azure) => "For containers anyone can read",
        (Choice::Public, _) => "For buckets anyone can read",
    }
}

fn shape(provider: Provider) -> &'static str {
    match provider {
        Provider::Azure => "mystorage/logs/app",
        _ => "my-logs/app/production",
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Pasted {
    provider: Provider,
    address: String,
    endpoint: Option<String>,
}

fn pasted(text: &str) -> Option<Pasted> {
    let (scheme, rest) = text.trim_start().split_once("://")?;
    if let Some(provider) = Provider::ALL
        .into_iter()
        .find(|each| each.scheme() == scheme)
    {
        return Some(Pasted {
            provider,
            address: rest.into(),
            endpoint: None,
        });
    }
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let (host, path) = rest.split_once('/')?;
    if host.is_empty() || path.is_empty() {
        return None;
    }
    if let Some(account) = host.strip_suffix(".blob.core.windows.net") {
        return Some(Pasted {
            provider: Provider::Azure,
            address: format!("{account}/{path}"),
            endpoint: None,
        });
    }
    let web_page = [
        ".amazonaws.com",
        ".google.com",
        ".googleapis.com",
        ".azure.com",
    ];
    if web_page.iter().any(|end| host.ends_with(end)) {
        return None;
    }
    Some(Pasted {
        provider: Provider::S3,
        address: path.into(),
        endpoint: Some(format!("{scheme}://{host}")),
    })
}

fn not_an_address(text: &str) -> String {
    if text.contains(".amazonaws.com") || text.contains("aws.amazon.com") {
        "Paste the s3:// address instead. The AWS console calls it the S3 URI.".into()
    } else if text.contains("console.cloud.google.com") || text.contains(".googleapis.com") {
        "Paste the gs:// address instead of the web address.".into()
    } else {
        format!("{text} isn’t a bucket address.")
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Reading {
    Hint(&'static str),
    Wrong(SharedString),
    Opens(Vec<(String, bool)>),
}

fn reading(typed: &Typed) -> Reading {
    if typed.address.trim().trim_matches('/').is_empty() {
        return Reading::Hint(match typed.provider {
            Provider::Azure => "The storage account, then the container and any folder inside it.",
            _ => "A bucket, then any folder inside it. A pasted address works too.",
        });
    }
    let (bucket, folder) = match typed.place() {
        Ok(place) => place,
        Err(problem) => return Reading::Wrong(problem),
    };
    let plain = |text: &str| (text.to_string(), false);
    let name = |text: &str| (text.to_string(), true);
    let holds = match bucket.provider {
        Provider::Azure => "container",
        _ => "bucket",
    };
    let mut parts = if folder.is_empty() {
        vec![
            plain(&format!("Opens the {holds} ")),
            name(&bucket.container),
        ]
    } else {
        vec![
            plain("Opens the folder "),
            name(&folder),
            plain(&format!(" in the {holds} ")),
            name(&bucket.container),
        ]
    };
    if bucket.provider == Provider::Azure {
        parts.extend([plain(", storage account "), name(&bucket.account)]);
    }
    let endpoint = typed.endpoint.trim().trim_end_matches('/');
    if typed.own && bucket.provider == Provider::S3 && !endpoint.is_empty() {
        let host = endpoint
            .split_once("://")
            .map_or(endpoint, |(_, host)| host);
        parts.extend([plain(", at "), name(host)]);
    }
    parts.push(plain("."));
    Reading::Opens(parts)
}

fn reading_line(reading: Reading, t: &Theme) -> gpui::Div {
    let line = div().text_size(px(13.)).text_color(t.muted);
    match reading {
        Reading::Hint(text) => line.child(text),
        Reading::Wrong(text) => line.text_color(t.warn).child(text),
        Reading::Opens(parts) => {
            let mut text = String::new();
            let mut names: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
            for (part, named) in parts {
                if named {
                    let style = HighlightStyle {
                        color: Some(t.ink),
                        font_weight: Some(FontWeight::SEMIBOLD),
                        ..HighlightStyle::default()
                    };
                    names.push((text.len()..text.len() + part.len(), style));
                }
                text.push_str(&part);
            }
            line.child(StyledText::new(text).with_highlights(names))
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Typed {
    pub provider: Provider,
    pub choice: Choice,
    pub address: String,
    pub own: bool,
    pub profile: String,
    pub key_id: String,
    pub key_file: String,
    pub region: String,
    pub endpoint: String,
}

impl Typed {
    pub fn of(bucket: &Bucket, folder: &str) -> Self {
        let address = bucket.address(folder);
        let mut typed = Self {
            provider: bucket.provider,
            address: address
                .split_once("://")
                .map_or_else(String::new, |(_, rest)| rest.into()),
            own: bucket.provider == Provider::S3 && !bucket.endpoint.is_empty(),
            region: bucket.region.clone(),
            endpoint: bucket.endpoint.clone(),
            ..Self::default()
        };
        match &bucket.access {
            Access::Computer => {}
            Access::Profile(name) => {
                typed.choice = Choice::Profile;
                typed.profile = name.clone();
            }
            Access::Key(id) => {
                typed.choice = Choice::Key;
                typed.key_id = id.clone();
            }
            Access::KeyFile(path) => {
                typed.choice = Choice::KeyFile;
                typed.key_file = short_path(path);
            }
            Access::Public => typed.choice = Choice::Public,
        }
        typed
    }

    pub fn place(&self) -> Result<(Bucket, String), SharedString> {
        let typed = self.address.trim().trim_start_matches('/');
        if typed.is_empty() {
            return Err(match self.provider {
                Provider::Azure => "Enter a storage account and container to open.",
                _ => "Enter a bucket to open.",
            }
            .into());
        }
        let address = if typed.contains("://") {
            typed.to_string()
        } else if self.provider == Provider::Azure && !typed.trim_end_matches('/').contains('/') {
            return Err(
                "Add the container after the storage account, as in mystorage/logs.".into(),
            );
        } else {
            format!("{}://{typed}", self.provider.scheme())
        };
        match Bucket::parse(&address) {
            Some(Ok(place)) => Ok(place),
            Some(Err(problem)) => Err(problem.into()),
            None => Err(not_an_address(typed).into()),
        }
    }

    pub fn bucket(&self) -> Result<(Bucket, String), SharedString> {
        let (mut bucket, folder) = self.place()?;
        let region = self.region.trim();
        if bucket.provider == Provider::S3 && !region.is_empty() {
            bucket.region = region.into();
        }
        let own = self.own && bucket.provider == Provider::S3;
        let endpoint = self.endpoint.trim().trim_end_matches('/');
        if !endpoint.is_empty() && (own || bucket.provider != Provider::S3) {
            bucket.endpoint = if endpoint.contains("://") {
                endpoint.into()
            } else {
                format!("https://{endpoint}")
            };
        }
        if own && bucket.endpoint.is_empty() {
            return Err("Enter your S3 service’s endpoint.".into());
        }
        let choice = if choices(bucket.provider).contains(&self.choice) {
            self.choice
        } else {
            Choice::Computer
        };
        let access = match choice {
            Choice::Computer => None,
            Choice::Profile => {
                let profile = self.profile.trim();
                if profile.is_empty() {
                    return Err("Enter the AWS profile to use.".into());
                }
                Some(Access::Profile(profile.into()))
            }
            Choice::Key if bucket.provider == Provider::Azure => Some(Access::Key(String::new())),
            Choice::Key => {
                let id = self.key_id.trim();
                if id.is_empty() {
                    return Err("Enter the access key ID.".into());
                }
                Some(Access::Key(id.into()))
            }
            Choice::KeyFile => {
                let path = self.key_file.trim();
                if path.is_empty() {
                    return Err("Choose a service account key file.".into());
                }
                Some(Access::KeyFile(long_path(path)))
            }
            Choice::Public => Some(Access::Public),
        };
        if let Some(access) = access {
            bucket.access = access;
        }
        bucket.name = bucket.default_name();
        Ok((bucket, folder))
    }
}

pub(super) fn sign_note(bucket: &Bucket) -> String {
    let how = match &bucket.access {
        Access::Computer => "this computer’s sign-in".into(),
        Access::Profile(name) => format!("profile {name}"),
        Access::Key(_) if bucket.provider == Provider::Azure => "account key".into(),
        Access::Key(_) => "access key".into(),
        Access::KeyFile(_) => "key file".into(),
        Access::Public => "no sign-in".into(),
    };
    format!("{}, {how}", bucket.provider.label())
}

pub(super) struct CloudForm {
    provider: Provider,
    choice: Choice,
    own: bool,
    elsewhere: bool,
    address: Entity<TextInput>,
    profile: Entity<TextInput>,
    key_id: Entity<TextInput>,
    key_file: Entity<TextInput>,
    region: Entity<TextInput>,
    endpoint: Entity<TextInput>,
    pub opening: String,
}

impl CloudForm {
    pub fn new(window: &mut Window, cx: &mut Context<Connect>) -> Self {
        let address = cx.new(|cx| {
            TextInput::new("Bucket address", window, cx)
                .mono()
                .bare()
                .placeholder(shape(Provider::default()))
        });
        let mut input = |label: &'static str, hint: &'static str| {
            cx.new(|cx| TextInput::new(label, window, cx).mono().placeholder(hint))
        };
        Self {
            provider: Provider::default(),
            choice: Choice::default(),
            own: false,
            elsewhere: false,
            address,
            profile: input("AWS profile", "default"),
            key_id: input("Access key ID", "AKIA…"),
            key_file: input("Service account key file", "~/key.json"),
            region: input("Region", "Usually not needed"),
            endpoint: input("Endpoint", "https://…"),
            opening: String::new(),
        }
    }

    pub fn inputs(&self) -> [Entity<TextInput>; 6] {
        [
            self.address.clone(),
            self.profile.clone(),
            self.key_id.clone(),
            self.key_file.clone(),
            self.region.clone(),
            self.endpoint.clone(),
        ]
    }

    pub fn address(&self) -> Entity<TextInput> {
        self.address.clone()
    }

    pub fn typed(&self, cx: &App) -> Typed {
        let text = |input: &Entity<TextInput>| input.read(cx).text().to_string();
        Typed {
            provider: self.provider,
            choice: self.choice,
            address: text(&self.address),
            own: self.own,
            profile: text(&self.profile),
            key_id: text(&self.key_id),
            key_file: text(&self.key_file),
            region: text(&self.region),
            endpoint: text(&self.endpoint),
        }
    }

    pub fn show(&mut self, typed: Typed, cx: &mut Context<Connect>) {
        self.set_provider(typed.provider, cx);
        self.choice = typed.choice;
        self.set_own(typed.own, cx);
        self.elsewhere = false;
        let texts = [
            typed.address,
            typed.profile,
            typed.key_id,
            typed.key_file,
            typed.region,
            typed.endpoint,
        ];
        for (input, text) in self.inputs().into_iter().zip(texts) {
            input.update(cx, |input, cx| input.set_text(text, cx));
        }
    }

    fn set_own(&mut self, own: bool, cx: &mut Context<Connect>) {
        self.own = own;
        let hint = if own { "" } else { "AKIA…" };
        self.key_id
            .update(cx, |input, cx| input.set_placeholder(hint, cx));
    }

    fn set_provider(&mut self, provider: Provider, cx: &mut Context<Connect>) {
        self.provider = provider;
        self.address
            .update(cx, |input, cx| input.set_placeholder(shape(provider), cx));
    }
}

impl Connect {
    pub(super) fn pick_bucket(&mut self, at: Option<usize>, cx: &mut Context<Self>) {
        let typed = at
            .and_then(|at| {
                let workspace = &self.model.read(cx).workspace;
                let bucket = workspace.buckets.get(at)?;
                let location = Location::Cloud(bucket.name.clone());
                let folder = workspace
                    .sources
                    .iter()
                    .rev()
                    .find(|source| source.location == location)
                    .map_or("", |source| source.folder.as_str());
                Some(Typed::of(bucket, folder))
            })
            .unwrap_or_default();
        self.cloud.show(typed, cx);
    }

    fn pick_provider(&mut self, provider: Provider, cx: &mut Context<Self>) {
        if provider == self.cloud.provider {
            return;
        }
        if matches!(self.mode, Mode::Bucket(_)) {
            self.mode = Mode::NewBucket;
        }
        self.cloud.set_provider(provider, cx);
        self.cloud.choice = Choice::default();
        self.cloud.set_own(false, cx);
        self.cloud.elsewhere = false;
        for input in [&self.cloud.region, &self.cloud.endpoint] {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
        self.problem = SharedString::default();
        cx.notify();
    }

    fn use_own(&mut self, own: bool, cx: &mut Context<Self>) {
        if own == self.cloud.own {
            return;
        }
        self.cloud.set_own(own, cx);
        if own {
            if self.cloud.choice == Choice::Computer {
                self.cloud.choice = Choice::Key;
            }
        } else {
            if self.cloud.choice == Choice::Key && self.cloud.key_id.read(cx).text().is_empty() {
                self.cloud.choice = Choice::Computer;
            }
            self.cloud
                .region
                .update(cx, |input, cx| input.set_text("", cx));
        }
        self.problem = SharedString::default();
        cx.notify();
    }

    pub(super) fn absorb_address(&mut self, cx: &mut Context<Self>) {
        let Some(found) = pasted(self.cloud.address.read(cx).text()) else {
            return;
        };
        self.pick_provider(found.provider, cx);
        if let Some(endpoint) = found.endpoint {
            self.cloud
                .endpoint
                .update(cx, |input, cx| input.set_text(endpoint, cx));
            self.use_own(true, cx);
        }
        self.cloud
            .address
            .update(cx, |input, cx| input.set_text(found.address, cx));
        cx.notify();
    }

    pub(super) fn connect_cloud(&mut self, cx: &mut Context<Self>) {
        if self.connecting.is_some() && !self.stalled {
            return;
        }
        match self.cloud.typed(cx).bucket() {
            Ok((mut bucket, folder)) => {
                let buckets = &self.model.read(cx).workspace.buckets;
                if let Some(held) = buckets.iter().find(|held| held.same_place(&bucket)) {
                    bucket.name = held.name.clone();
                }
                self.problem = SharedString::default();
                self.connecting = Some(bucket.name.clone());
                self.cloud.opening = folder;
                self.stalled = false;
                self.model.update(cx, |model, cx| {
                    model.dismiss_problem(cx);
                    model.send(Command::ConnectBucket(bucket));
                });
            }
            Err(problem) => self.problem = problem,
        }
        cx.notify();
    }

    fn forget_bucket(&mut self, name: String, cx: &mut Context<Self>) {
        let location = Location::Cloud(name.clone());
        let workspace = &self.model.read(cx).workspace;
        if workspace
            .sources
            .iter()
            .any(|source| source.location == location)
        {
            self.problem = "A project still reads from this bucket.".into();
        } else {
            self.model
                .update(cx, |model, cx| model.change(Change::ForgetBucket(name), cx));
            self.pick(Mode::NewBucket, cx);
        }
        cx.notify();
    }

    fn browse_key_file(&mut self, cx: &mut Context<Self>) {
        let options = gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use this key".into()),
        };
        self.browse(options, cx, |this, paths, cx| {
            if let Some(path) = paths.first() {
                this.cloud
                    .key_file
                    .update(cx, |input, cx| input.set_text(short_path(path), cx));
            }
        });
    }

    fn stored_on(&self, cx: &mut Context<Self>) -> Field {
        let form = &self.cloud;
        let own = form.own;
        let places = [
            ("AWS", "The region is found for you", false),
            (
                "Another S3 service",
                "Cloudflare R2, MinIO and others like them",
                true,
            ),
        ]
        .map(|(name, note, theirs)| {
            Radio::new(("stored", usize::from(theirs)), name, own == theirs)
                .aside(px(NAMES))
                .note(note)
                .on_select(cx.listener(move |this, _: &(), _, cx| this.use_own(theirs, cx)))
        });
        let region_set = !form.region.read(cx).text().is_empty();
        let region = |label: &'static str| {
            div()
                .w(px(180.))
                .flex_none()
                .child(Field::new(label, form.region.clone()))
        };
        let [aws, theirs] = places;
        Field::new(
            "Stored on",
            stack(8.)
                .pt(px(3.))
                .child(aws)
                .when(!own && region_set, |this| {
                    this.child(div().pl(px(UNDER_NAME)).child(region("Region")))
                })
                .child(theirs)
                .when(own, |this| {
                    this.child(
                        div()
                            .flex()
                            .gap(px(14.))
                            .pl(px(UNDER_NAME))
                            .child(
                                div().flex_1().min_w_0().child(
                                    Field::new("Endpoint", form.endpoint.clone())
                                        .note("The S3 API address your service shows you."),
                                ),
                            )
                            .child(region("Region (optional)")),
                    )
                }),
        )
    }

    fn sign_in(&self, cx: &mut Context<Self>) -> Field {
        let form = &self.cloud;
        let (provider, choice, own) = (form.provider, form.choice, form.own);
        let ways: Vec<_> = choices(provider)
            .iter()
            .enumerate()
            .map(|(at, &each)| {
                let radio = Radio::new(("way", at), choice_name(each, provider), choice == each)
                    .aside(px(NAMES))
                    .note(choice_note(each, provider, own))
                    .on_select(cx.listener(move |this, _: &(), _, cx| {
                        this.cloud.choice = each;
                        this.problem = SharedString::default();
                        cx.notify();
                    }));
                let detail = match each {
                    _ if choice != each => None,
                    Choice::Profile => Some(div().max_w(px(260.)).child(form.profile.clone())),
                    Choice::Key if provider == Provider::S3 => Some(
                        div()
                            .max_w(px(360.))
                            .child(Field::new("Access key ID", form.key_id.clone())),
                    ),
                    Choice::KeyFile => Some(
                        div().flex().gap(px(8.)).child(form.key_file.clone()).child(
                            Button::new("browse-key-file", "Browse")
                                .size(ButtonSize::Medium)
                                .aria_label("Browse for a service account key file")
                                .on_click(cx.listener(|this, _, _, cx| this.browse_key_file(cx))),
                        ),
                    ),
                    _ => None,
                };
                stack(8.)
                    .child(radio)
                    .children(detail.map(|detail| detail.ml(px(UNDER_NAME))))
            })
            .collect();
        Field::new("Sign in with", stack(8.).pt(px(3.)).children(ways))
    }

    pub(super) fn cloud_body(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = cx.theme().clone();
        let form = &self.cloud;
        let provider = form.provider;
        let typed = form.typed(cx);
        let saved = match self.mode {
            Mode::Bucket(at) => self.model.read(cx).workspace.buckets.get(at).cloned(),
            _ => None,
        };
        let title = saved.as_ref().map_or_else(
            || "Open logs in cloud storage".to_string(),
            |bucket| format!("Open logs in {}", bucket.name),
        );
        let failed = self
            .model
            .read(cx)
            .problem
            .as_ref()
            .map(|p| format!("{} {}", p.what, p.next));
        let problem: SharedString = if self.problem.is_empty() {
            failed.map(SharedString::from).unwrap_or_default()
        } else {
            self.problem.clone()
        };
        let busy = self.connecting.is_some() && !self.stalled;
        let providers = Segments::new(
            "provider",
            "Provider",
            Provider::ALL.map(Provider::label),
            Provider::ALL
                .iter()
                .position(|&each| each == provider)
                .unwrap_or_default(),
        )
        .on_select(
            cx.listener(|this, at: &usize, _, cx| this.pick_provider(Provider::ALL[*at], cx)),
        );
        let address = stack(8.)
            .child(AddressBar::new(
                format!("{}://", provider.scheme()),
                form.address.clone(),
            ))
            .child(reading_line(reading(&typed), &t));
        let stored = (provider == Provider::S3).then(|| self.stored_on(cx));
        let sign_in = self.sign_in(cx);
        let endpoint = (provider != Provider::S3).then(|| {
            if self.cloud.elsewhere || !typed.endpoint.is_empty() {
                Field::new("Endpoint (optional)", self.cloud.endpoint.clone())
                    .note("Only for a private or test endpoint.")
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .ml(px(-5.))
                    .child(
                        Button::new("other-endpoint", "Use a different endpoint")
                            .link()
                            .muted()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cloud.elsewhere = true;
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            }
        });
        let connect = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .child(
                Button::new("connect-cloud", if busy { "Connecting" } else { "Connect" })
                    .primary()
                    .size(ButtonSize::Large)
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.connect_cloud(cx))),
            )
            .child(div().flex_1().min_w_0().text_color(t.error).child(problem));
        stack(20.)
            .child(
                PageTitle::new(title)
                    .about("Files are read straight from the bucket. Nothing there is changed."),
            )
            .child(stack(12.).child(providers).child(address))
            .children(stored)
            .child(sign_in)
            .children(endpoint)
            .child(connect)
            .children(saved.map(|bucket| {
                div().flex().ml(px(-5.)).child(
                    Button::new("forget-bucket", "Forget this bucket")
                        .link()
                        .muted()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.forget_bucket(bucket.name.clone(), cx)
                        })),
                )
            }))
    }
}

impl Files {
    pub(super) fn add_folder(&mut self, cx: &mut Context<Self>) {
        let load = load_for(self.span);
        let follow = self.follow;
        self.model.update(cx, |model, cx| {
            let Some(Listing {
                location, folder, ..
            }) = model.listing.take()
            else {
                return;
            };
            let project = model.current();
            if !follow {
                model.quiet(project, location.clone(), vec![EVERY_FILE.into()]);
            }
            model.send(Command::AddFolder {
                project,
                location,
                folder,
                load,
            });
            model.open(project, None, cx);
        });
        cx.emit(Go(Screen::Viewer));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(provider: Provider, address: &str) -> Typed {
        Typed {
            provider,
            address: address.into(),
            ..Typed::default()
        }
    }

    fn line(typed: &Typed) -> String {
        match reading(typed) {
            Reading::Hint(text) => text.into(),
            Reading::Wrong(text) => text.into(),
            Reading::Opens(parts) => parts.into_iter().map(|(part, _)| part).collect(),
        }
    }

    #[test]
    fn a_plain_name_or_an_address_is_accepted() {
        let (bucket, folder) = typed(Provider::S3, " logs ").bucket().unwrap();
        assert_eq!((bucket.name.as_str(), folder.as_str()), ("s3://logs", ""));
        let inside = typed(Provider::S3, "/logs/prod/api/");
        assert_eq!(inside.bucket().unwrap().1, "prod/api");
        let (bucket, folder) = typed(Provider::S3, "gs://other/x").bucket().unwrap();
        assert_eq!(
            (bucket.provider, bucket.container.as_str(), folder.as_str()),
            (Provider::Gcs, "other", "x")
        );
        let (bucket, folder) = typed(Provider::Azure, "acct/logs/app").bucket().unwrap();
        assert_eq!(
            (
                bucket.account.as_str(),
                bucket.container.as_str(),
                folder.as_str()
            ),
            ("acct", "logs", "app")
        );
        assert!(typed(Provider::Gcs, "not a bucket").bucket().is_err());
        assert!(typed(Provider::Azure, "logs/").bucket().is_err());
        assert!(typed(Provider::S3, "").bucket().is_err());
    }

    #[test]
    fn each_way_to_sign_in_needs_its_own_field() {
        let mut profile = typed(Provider::S3, "logs");
        profile.choice = Choice::Profile;
        assert!(profile.bucket().is_err());
        profile.profile = "work".into();
        assert_eq!(
            profile.bucket().unwrap().0.access,
            Access::Profile("work".into())
        );
        let mut key = typed(Provider::S3, "logs");
        key.choice = Choice::Key;
        assert!(key.bucket().is_err());
        let mut azure = typed(Provider::Azure, "acct/logs");
        azure.choice = Choice::Key;
        assert_eq!(azure.bucket().unwrap().0.access, Access::Key(String::new()));
        let mut swapped = typed(Provider::Gcs, "logs");
        swapped.choice = Choice::Profile;
        assert_eq!(swapped.bucket().unwrap().0.access, Access::Computer);
    }

    #[test]
    fn endpoints_get_a_scheme_and_saved_buckets_read_back_the_same() {
        let mut own = typed(Provider::S3, "logs");
        own.own = true;
        own.endpoint = "minio.local:9000/".into();
        own.region = "eu-west-1".into();
        own.choice = Choice::Key;
        own.key_id = "AKIA1".into();
        let (bucket, _) = own.bucket().unwrap();
        assert_eq!(bucket.endpoint, "https://minio.local:9000");
        assert_eq!(
            Typed::of(&bucket, "a").bucket().unwrap(),
            (bucket, "a".into())
        );
    }

    #[test]
    fn an_endpoint_counts_only_for_another_service_which_needs_one() {
        let mut aws = typed(Provider::S3, "logs");
        aws.endpoint = "https://old.example".into();
        assert!(aws.bucket().unwrap().0.endpoint.is_empty());
        let mut own = typed(Provider::S3, "logs");
        own.own = true;
        assert!(own.bucket().is_err());
    }

    #[test]
    fn a_pasted_address_is_split_into_its_parts() {
        let split =
            |text: &str| pasted(text).map(|found| (found.provider, found.address, found.endpoint));
        assert_eq!(
            split("gs://logs/app"),
            Some((Provider::Gcs, "logs/app".into(), None))
        );
        assert_eq!(split("s3://"), Some((Provider::S3, String::new(), None)));
        assert_eq!(
            split("https://acct.blob.core.windows.net/logs/app"),
            Some((Provider::Azure, "acct/logs/app".into(), None))
        );
        assert_eq!(
            split("https://1234.r2.cloudflarestorage.com/logs/app"),
            Some((
                Provider::S3,
                "logs/app".into(),
                Some("https://1234.r2.cloudflarestorage.com".into())
            ))
        );
        for left in [
            "logs/app",
            "https://minio.local:9000",
            "https://minio.local:9000/",
            "https://my-logs.s3.amazonaws.com/app",
            "https://console.cloud.google.com/storage/browser/logs",
            "ftp://host/path",
        ] {
            assert_eq!(split(left), None, "{left}");
        }
    }

    #[test]
    fn the_line_under_the_address_says_what_will_open() {
        assert_eq!(line(&typed(Provider::S3, "logs")), "Opens the bucket logs.");
        assert_eq!(
            line(&typed(Provider::Azure, "acct/logs/app")),
            "Opens the folder app in the container logs, storage account acct."
        );
        let mut own = typed(Provider::S3, "logs/api");
        own.own = true;
        own.endpoint = "http://localhost:9000/".into();
        assert_eq!(
            line(&own),
            "Opens the folder api in the bucket logs, at localhost:9000."
        );
        assert!(matches!(
            reading(&typed(Provider::S3, "")),
            Reading::Hint(_)
        ));
        assert!(matches!(
            reading(&typed(Provider::S3, "a//b")),
            Reading::Wrong(_)
        ));
        assert!(line(&typed(Provider::S3, "https://x.s3.amazonaws.com/y")).contains("S3 URI"));
    }
}
