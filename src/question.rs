use gpui::{
    Context, Entity, Focusable, FontWeight, SharedString, Subscription, Window, deferred, div,
    prelude::*, px,
};
use pulse_core::{Answer, Question, Secret};
use pulse_design::*;

use crate::model::Model;

pub struct Questions {
    model: Entity<Model>,
    shown: Option<u64>,
    secret: Option<Entity<TextInput>>,
    _input: Option<Subscription>,
    _model: Subscription,
}

impl Questions {
    pub fn new(model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe_in(&model, window, |this, _, window, cx| {
            this.follow(window, cx)
        });
        Self {
            model,
            shown: None,
            secret: None,
            _input: None,
            _model: subscription,
        }
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.model.read(cx).questions.first();
        let id = next.map(|(id, _)| *id);
        if id == self.shown {
            return;
        }
        let wants_text = matches!(
            next,
            Some((
                _,
                Question::Password { .. }
                    | Question::Passphrase { .. }
                    | Question::SecretKey { .. }
            ))
        );
        self.shown = id;
        self.secret = None;
        self._input = None;
        if wants_text {
            let input = cx.new(|cx| TextInput::new("Secret", window, cx).secret());
            window.focus(&input.focus_handle(cx), cx);
            self._input = Some(cx.subscribe(&input, |this, _, event, cx| {
                if *event == TextInputEvent::Submitted {
                    this.send_secret(cx);
                }
            }));
            self.secret = Some(input);
        }
        cx.notify();
    }

    fn answer(&mut self, answer: Answer, cx: &mut Context<Self>) {
        if let Some(id) = self.shown {
            self.model
                .update(cx, |model, cx| model.answer(id, answer, cx));
        }
    }

    fn send_secret(&mut self, cx: &mut Context<Self>) {
        let Some(input) = &self.secret else { return };
        let text = input.read(cx).text().to_string();
        if !text.is_empty() {
            self.answer(Answer::Secret(Secret::new(text)), cx);
        }
    }

    fn buttons(&self, yes: &'static str, cx: &mut Context<Self>) -> gpui::Div {
        let secret = self.secret.is_some();
        div()
            .flex()
            .justify_end()
            .gap(px(10.))
            .child(
                Button::new("no", if secret { "Cancel" } else { "Don’t connect" })
                    .size(ButtonSize::Medium)
                    .on_click(cx.listener(|this, _, _, cx| this.answer(Answer::Cancel, cx))),
            )
            .child(
                Button::new("yes", yes)
                    .primary()
                    .size(ButtonSize::Medium)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if secret {
                            this.send_secret(cx);
                        } else {
                            this.answer(Answer::Trust, cx);
                        }
                    })),
            )
    }
}

impl Render for Questions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let Some((_, question)) = self.model.read(cx).questions.first().cloned() else {
            return div();
        };
        let (title, body, yes): (SharedString, SharedString, &'static str) = match &question {
            Question::TrustServer { server, .. } => (
                "Is this the right server?".into(),
                format!(
                    "You haven’t connected to {server} from this computer before. Compare this fingerprint with one from whoever runs the server."
                )
                .into(),
                "Trust and connect",
            ),
            Question::Password { server, user } => (
                format!("Password for {user} on {server}").into(),
                "It’s saved in your system keychain once it works.".into(),
                "Sign in",
            ),
            Question::Passphrase { key } => (
                "Passphrase for your key".into(),
                format!(
                    "{} is protected. The passphrase is saved in your system keychain once it works.",
                    crate::ui::short_path(key)
                )
                .into(),
                "Unlock",
            ),
            Question::SecretKey { bucket, id } => (
                if id.is_empty() {
                    format!("Account key for {bucket}").into()
                } else {
                    format!("Secret access key for {id}").into()
                },
                "It’s saved in your system keychain once it works.".into(),
                "Sign in",
            ),
        };
        let fingerprint = match question {
            Question::TrustServer {
                key_type,
                fingerprint,
                ..
            } => Some(CodeBox::new(fingerprint).label(key_type)),
            _ => None,
        };
        let buttons = self.buttons(yes, cx);
        let card = div()
            .id("question")
            .occlude()
            .flex()
            .flex_col()
            .w_full()
            .max_w(px(520.))
            .gap(px(14.))
            .px(px(24.))
            .py(px(22.))
            .bg(t.ground)
            .border_1()
            .border_color(t.line)
            .rounded(px(8.))
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(div().text_color(t.muted).child(body))
            .children(fingerprint)
            .children(self.secret.clone())
            .child(buttons);
        div().absolute().top_0().left_0().size_full().child(
            deferred(
                div()
                    .id("question-scrim")
                    .occlude()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(20.))
                    .bg(t.scrim)
                    .child(card),
            )
            .with_priority(3),
        )
    }
}
