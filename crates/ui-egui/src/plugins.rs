//! The Plugins page: the shared plugin manager over every installed Craft app. One suite store,
//! installed once and turned on per app. Desktop only: the web build has no plugin store.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use craft_ext_manager::ui::{self, Theme};
use craft_ext_manager::{Action, AppInfo, Backend, Card, CatalogueError, Effect, Job, Model, Outcome, Plugin, Scope, Source, TextKind, Word};

use crate::i18n::fmt;
use crate::model::AppEntry;
use crate::theme::Tokens;

type SharedBackend = Arc<Mutex<Box<dyn Backend + Send>>>;

/// The backend the page works against. The one place to switch to the real suite store.
pub(crate) fn plugins_backend() -> Box<dyn Backend + Send> {
    Box::new(NoStore)
}

/// A suite without a store: nothing installed and no catalogue to reach.
struct NoStore;

impl Backend for NoStore {
    fn installed(&mut self) -> Vec<Plugin> {
        Vec::new()
    }

    fn catalogue(&mut self) -> Result<Vec<Card>, CatalogueError> {
        Err(CatalogueError::Offline)
    }

    fn install(&mut self, _source: Source) -> Result<String, String> {
        Err(unavailable())
    }

    fn uninstall(&mut self, _id: &str) -> Result<(), String> {
        Err(unavailable())
    }

    fn enable(&mut self, _id: &str, _app: &str, _grants: &[String], _full_access: bool) -> Result<(), String> {
        Err(unavailable())
    }

    fn disable(&mut self, _id: &str, _app: &str) -> Result<(), String> {
        Err(unavailable())
    }

    fn update(&mut self, _id: &str) -> Result<(), String> {
        Err(unavailable())
    }

    fn rollback(&mut self, _id: &str) -> Result<(), String> {
        Err(unavailable())
    }

    fn text(&mut self, _id: &str, _kind: TextKind) -> Option<String> {
        None
    }
}

fn unavailable() -> String {
    "The plugin store is not available".to_string()
}

/// The installed Craft apps, with the versions found, in the launcher's order.
pub(crate) fn suite_apps(entries: &[AppEntry]) -> Vec<AppInfo> {
    entries
        .iter()
        .filter_map(|e| {
            let installed = e.installed.as_ref()?;
            let version = installed.version.as_ref().map(ToString::to_string).unwrap_or_default();
            Some(AppInfo { id: e.app.id.to_string(), name: e.app.name.to_string(), version })
        })
        .collect()
}

fn theme(t: &Tokens) -> Theme {
    Theme {
        text: t.ink,
        muted: t.muted,
        accent: t.accent_ink,
        warn: t.warn,
        error: t.bad,
        official: t.accent_ink,
        verified: t.good,
        community: t.muted,
        local: t.faint,
    }
}

pub(crate) struct PluginsTab {
    backend: SharedBackend,
    model: Option<Model>,
    apps: Vec<AppInfo>,
    jobs: Sender<Outcome>,
    done: Receiver<Outcome>,
}

impl PluginsTab {
    pub(crate) fn new() -> PluginsTab {
        let (jobs, done) = channel();
        PluginsTab { backend: Arc::new(Mutex::new(plugins_backend())), model: None, apps: Vec::new(), jobs, done }
    }

    /// Draws the page for the apps that are installed now.
    pub(crate) fn ui(&mut self, ui: &mut egui::Ui, apps: Vec<AppInfo>) -> Option<String> {
        let ctx = ui.ctx().clone();
        let mut effects = Vec::new();
        if self.model.is_none() || self.apps != apps {
            let mut model = Model::new(Scope::Suite { apps: apps.clone() });
            effects.extend(model.apply(Action::Refresh));
            self.model = Some(model);
            self.apps = apps;
        }
        let Some(model) = self.model.as_mut() else { return None };
        while let Ok(outcome) = self.done.try_recv() {
            effects.extend(model.apply(Action::Finished(outcome)));
        }
        let words = |word: Word| word.english().to_string();
        effects.extend(ui::show(model, ui, &theme(&Tokens::get(&ctx)), &words));
        let notice = self.carry_out(effects, &ctx);
        if self.model.as_ref().is_some_and(Model::busy) {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        notice
    }

    /// Starts the jobs and returns the message the launcher should toast, if any.
    fn carry_out(&mut self, effects: Vec<Effect>, ctx: &egui::Context) -> Option<String> {
        let model = self.model.as_ref()?;
        let mut notice = None;
        for effect in effects {
            match effect {
                Effect::Work(job) => spawn(&self.backend, job, self.jobs.clone(), ctx.clone()),
                Effect::OpenSettings { plugin, .. } | Effect::RestartPlugin(plugin) => {
                    let app = model
                        .installed()
                        .iter()
                        .find(|p| p.card.id == plugin)
                        .and_then(|p| p.enabled.first())
                        .and_then(|e| self.apps.iter().find(|a| a.id == e.app))
                        .map_or_else(|| tl!("the app").to_string(), |a| a.name.clone());
                    notice = Some(fmt(tl!("Open {app} to change this plugin's settings"), &[("app", &app)]));
                }
                Effect::PickFile => notice = Some("Install from file is not available in the launcher yet".to_string()),
                Effect::Notice(text) => notice = Some(text),
            }
        }
        notice
    }
}

fn spawn(backend: &SharedBackend, job: Job, done: Sender<Outcome>, ctx: egui::Context) {
    let backend = Arc::clone(backend);
    let spawned = std::thread::Builder::new().name("plugins-job".into()).spawn(move || {
        let outcome = match backend.lock() {
            Ok(mut backend) => job.execute(backend.as_mut()),
            Err(poisoned) => job.execute(poisoned.into_inner().as_mut()),
        };
        let _ = done.send(outcome);
        ctx.request_repaint();
    });
    if let Err(e) = spawned {
        log::warn!("plugins job thread: {e}");
    }
}
