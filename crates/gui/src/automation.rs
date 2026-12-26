//! Stable names are independent of egui layout IDs and translated captions.
pub(crate) fn named(response: egui::Response, path: &str) -> egui::Response {
    mark(&response, path);
    response
}

pub(crate) fn field(response: egui::Response, path: &str) -> egui::Response {
    crate::classic::control(&response, crate::classic::Control::Field);
    named(response, path)
}

pub(crate) fn check(response: egui::Response, path: &str) -> egui::Response {
    named(response, path)
}

pub(crate) fn button(response: egui::Response, path: &str) -> egui::Response {
    crate::classic::control(&response, crate::classic::Control::Button);
    named(response, path)
}

pub(crate) fn combo<R>(inner: egui::InnerResponse<R>, path: &str) -> egui::InnerResponse<R> {
    mark(&inner.response, path);
    inner
}

/// What a script reads of a row besides its translated name: the exact name of a
/// profile, or a state in one fixed English word. Never a secret.
pub(crate) fn value(response: &egui::Response, text: &str) {
    response.ctx.accesskit_node_builder(response.id, |node| node.set_value(text));
}

/// A text that scripts read by its name: a state, a message, a fingerprint. Never a secret.
/// It is no target for the mouse, so it is known to UI Automation only.
pub(crate) fn text(response: &egui::Response, path: &str) {
    let path = scoped(path);
    response.ctx.accesskit_node_builder(response.id, |node| node.set_author_id(format!("shiba.{path}")));
}

/// A line that says what is wrong or what to mind, wherever it stands. Scripts read them all
/// together, to learn why something did not happen.
pub(crate) fn problem(response: &egui::Response) {
    text(response, &format!("problem.{:x}", key(&response.id)));
}

/// The line between two panels, which is dragged to resize them. `id` is the one the
/// panel was made with, `ui` the place it was shown in.
pub(crate) fn resize(ui: &egui::Ui, id: &'static str, path: &str) {
    if let Some(line) = ui.read_response(ui.scope_id().with(id).with("__resize")) { mark(&line, path); }
}

/// The lines behind the columns of a table, which are dragged to change their width.
/// `salt` is the one of the table that is drawn in `ui` next.
pub(crate) fn columns(ui: &egui::Ui, salt: impl std::hash::Hash + std::fmt::Debug, scope: &str, names: &[&str]) {
    let table = ui.scope_id().with(egui::IdSalt::new(salt));
    for (index, name) in names.iter().enumerate() {
        if let Some(line) = ui.ctx().read_response(table.with("resize_column").with(index)) { mark(&line, &format!("{scope}.{name}")); }
    }
}

/// A list or a page that scrolls: a script turns the wheel over it by its name.
pub(crate) trait Area {
    fn anchor(self, ui: &egui::Ui, path: &str) -> Self;
}

impl<R> Area for egui::scroll_area::ScrollAreaOutput<R> {
    fn anchor(self, ui: &egui::Ui, path: &str) -> Self {
        crate::classic::scrollbars(ui, &self);
        // Not a widget of its own: one over the content takes clicks away from what is inside.
        #[cfg(windows)]
        native::record_area(ui, self.inner_rect.intersect(ui.clip_rect()), &scoped(path));
        #[cfg(not(windows))]
        let _ = (ui, path);
        self
    }
}

/// A slider with its number beside it. The two halves of an egui slider change their
/// identity with the focus, so here each has a name of its own: `path` and `path.value`.
pub(crate) fn slider<N: egui::emath::Numeric>(ui: &mut egui::Ui, value: &mut N, range: std::ops::RangeInclusive<N>, step: f64, suffix: &str, label: egui::Id, path: &str) -> egui::Response {
    ui.horizontal(|ui| {
        let decimals = if step >= 1.0 { 0 } else if step >= 0.1 { 1 } else { 2 };
        let bar = ui.add(egui::Slider::new(value, range.clone()).step_by(step).show_value(false)).labelled_by(label);
        let span = range.end().to_f64() - range.start().to_f64();
        if span != 0.0 {
            crate::classic::slider(ui, &bar, ((value.to_f64() - range.start().to_f64()) / span) as f32);
        }
        mark(&bar, path);
        let number = ui.add(egui::DragValue::new(value).range(range).speed(step).fixed_decimals(decimals).suffix(suffix)).labelled_by(label);
        bar.union(field(number, &format!("{path}.value")))
    }).inner
}

/// Opaque per-process selectors: keep private filenames out of HWND captions.
pub(crate) fn key(value: impl std::hash::Hash) -> u64 {
    use std::hash::{BuildHasher, RandomState};
    static HASH: std::sync::LazyLock<RandomState> = std::sync::LazyLock::new(RandomState::new);
    HASH.hash_one(value)
}

pub(crate) fn instance() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

thread_local! {
    static SERVICE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    static PANE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

#[must_use]
pub(crate) struct PaneScope(Option<String>, std::marker::PhantomData<std::rc::Rc<()>>);

impl Drop for PaneScope {
    fn drop(&mut self) { PANE.set(self.0.take()); }
}

/// Keep submenus and editors attached to their own pane, including nested
/// remote-to-remote file views. The guard must stay on the rendering thread.
pub(crate) fn pane(path: String) -> PaneScope {
    PaneScope(PANE.replace(Some(path)), std::marker::PhantomData)
}

/// Scope repeated form rows for the duration of their synchronous UI callback.
pub(crate) fn service<R>(prefix: String, draw: impl FnOnce() -> R) -> R {
    struct Reset(Option<String>);
    impl Drop for Reset {
        fn drop(&mut self) { SERVICE.set(self.0.take()); }
    }
    let _reset = Reset(SERVICE.replace(Some(prefix)));
    draw()
}

/// The path with the pane or the service around it.
fn scoped(path: &str) -> String {
    let scoped = SERVICE.with_borrow(|scope| scope.as_ref().map(|prefix| {
        let suffix = path.strip_prefix("login.ssh.")
            .or_else(|| path.strip_prefix("services_ui.ssh_line."))
            .or_else(|| path.strip_prefix("services_ui.login_fields."))
            .or_else(|| path.strip_prefix("services_ui."))
            .unwrap_or(path);
        format!("{prefix}.{suffix}")
    }));
    let path = scoped.as_deref().unwrap_or(path);
    let panel = PANE.with_borrow(|scope| scope.as_ref()
        .filter(|_| !path.starts_with("session."))
        .map(|prefix| format!("{prefix}.{path}")));
    panel.unwrap_or_else(|| path.to_owned())
}

pub(crate) fn mark(response: &egui::Response, path: &str) {
    let path = &scoped(path);
    #[cfg(windows)]
    native::record(response, path);
    response.ctx.accesskit_node_builder(response.id, |node| {
        node.set_author_id(format!("shiba.{path}"));
    });
}

#[cfg(windows)]
pub(crate) mod native;

/// Watches every window that any test draws. A test fails as soon as something that a
/// person presses, chooses or types into has no name, or two of them on one screen have
/// the same one: `native` publishes neither, so a script could not reach them.
#[cfg(test)]
pub(crate) mod audit {
    use egui::accesskit::{Action, Role};

    struct Audit;

    pub(crate) fn install(ctx: &egui::Context) { ctx.add_plugin(Audit); }

    /// Not text, bars of a list and frames: those are read, or follow the list.
    fn is_control(role: Role) -> bool {
        matches!(role, Role::Button | Role::DefaultButton | Role::CheckBox | Role::Switch | Role::RadioButton | Role::ComboBox | Role::Link
            | Role::TextInput | Role::MultilineTextInput | Role::PasswordInput | Role::SearchInput | Role::SpinButton | Role::Slider
            | Role::ListItem | Role::ListBox | Role::ListBoxOption | Role::MenuItem | Role::Tab | Role::TreeItem
            | Role::DisclosureTriangle | Role::ColorWell | Role::Splitter | Role::Terminal | Role::Canvas)
    }

    pub(crate) fn faults(tree: &egui::accesskit::TreeUpdate) -> Vec<String> {
        let mut names = std::collections::BTreeSet::new();
        tree.nodes.iter().filter_map(|(_, node)| match node.author_id() {
            Some(name) => (!names.insert(name)).then(|| format!("two controls are named {name}")),
            None => (is_control(node.role()) && (node.supports_action(Action::Click) || node.supports_action(Action::Focus)))
                .then(|| format!("{:?} {:?} has no name", node.role(), node.label().or(node.value()).unwrap_or_default())),
        }).collect()
    }

    impl egui::Plugin for Audit {
        fn debug_name(&self) -> &'static str { "automation audit" }
        fn output_hook(&mut self, _: &egui::Context, output: &mut egui::FullOutput) {
            let Some(tree) = &output.platform_output.accesskit_update else { return };
            let faults = faults(tree);
            assert!(faults.is_empty(), "names for scripts, see docs/AUTOMATION.md: {}", faults.join("; "));
        }
    }

    /// These are no widgets, so the plugin above cannot see them.
    #[test]
    fn every_scrolling_area_has_a_name() {
        fn look(folder: &std::path::Path) {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() { look(&path); continue; }
                if path.extension().is_none_or(|e| e != "rs") || path.ends_with("automation.rs") || path.to_string_lossy().contains("tests") { continue; }
                let text = std::fs::read_to_string(&path).unwrap();
                let code = text.split("#[cfg(test)]\nmod ").next().unwrap();
                assert_eq!(code.matches("egui::ScrollArea::").count(), code.matches(".anchor(ui, ").count(), "{}: add .anchor(ui, \"…\") after show", path.display());
            }
        }
        look(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
    }

    #[test]
    fn a_nameless_control_and_a_name_used_twice_are_found() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut on = false;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.label("Only text");
            let _ = ui.button("Forgotten");
            for text in ["One", "Two"] { super::mark(&ui.button(text), "test.same"); }
            super::mark(&ui.checkbox(&mut on, "Named"), "test.named");
        });
        output.textures_delta.clear();
        let faults = faults(output.platform_output.accesskit_update.as_ref().unwrap());
        assert_eq!(faults, ["Button \"Forgotten\" has no name", "two controls are named shiba.test.same"]);
    }
}
