use std::sync::Mutex;
use std::sync::mpsc::{Sender, channel};
use std::thread::{self, JoinHandle};

use wxp_core::{
    Environment, Explorer, ExplorerError, Location, ObservedTab, PixelRect, Placement, TabSlot,
    WindowHandle, WindowInfo,
};

use crate::worker::Worker;

/// Screen rectangle of one tab item inside an Explorer window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabBounds {
    pub slot: TabSlot,
    pub bounds: PixelRect,
}

/// One tab entry for the shared desktop tab cache, read in a single worker job.
#[derive(Clone, Debug)]
pub struct TabIndexEntry {
    pub window: WindowHandle,
    pub index: u32,
    pub title: String,
    pub location: Location,
    pub active: bool,
}

type Job = Box<dyn FnOnce(&mut Worker) + Send + 'static>;

enum Message {
    Job(Job),
    Shutdown,
}

/// Handle to the dedicated Explorer worker thread.
///
/// Every COM, UI Automation and Win32 call runs on that single MTA thread, one
/// at a time. Methods block until the worker replies with a result. Dropping
/// the client stops the worker and joins it.
pub struct ExplorerClient {
    sender: Mutex<Option<Sender<Message>>>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl ExplorerClient {
    /// Spawns the worker thread and waits until it finished initializing
    /// (COM and UI Automation).
    pub fn start() -> Result<Self, ExplorerError> {
        let (sender, receiver) = channel::<Message>();
        let (ready_sender, ready_receiver) = channel::<Result<(), ExplorerError>>();

        let join = thread::Builder::new()
            .name("wxp-explorer".to_owned())
            .spawn(move || match Worker::new() {
                Ok(mut worker) => {
                    let _ = ready_sender.send(Ok(()));
                    while let Ok(message) = receiver.recv() {
                        match message {
                            Message::Shutdown => break,
                            Message::Job(job) => job(&mut worker),
                        }
                    }
                }
                Err(error) => {
                    let _ = ready_sender.send(Err(error));
                }
            })
            .map_err(|error| {
                ExplorerError::Other(format!("failed to spawn the Explorer worker: {error}"))
            })?;

        match ready_receiver.recv() {
            Ok(Ok(())) => Ok(Self {
                sender: Mutex::new(Some(sender)),
                join: Mutex::new(Some(join)),
            }),
            Ok(Err(error)) => {
                let _ = join.join();
                Err(error)
            }
            Err(_) => {
                let _ = join.join();
                Err(ExplorerError::Other(
                    "the Explorer worker stopped during startup".to_owned(),
                ))
            }
        }
    }

    /// Closes an entire Explorer window (all of its tabs).
    ///
    /// Not part of the core `Explorer` port: restore never closes windows.
    /// Used by tests and diagnostics to clean up scratch windows.
    pub fn close_window(&self, window: WindowHandle) -> Result<(), ExplorerError> {
        self.call(move |worker| worker.close_window(window))
    }

    /// Screen rectangles of the tabs of `window`, read through UI Automation.
    ///
    /// Not part of the core `Explorer` port: used by the desktop alias
    /// tooltip and future overlay UI.
    pub fn tab_bounds(&self, window: WindowHandle) -> Result<Vec<TabBounds>, ExplorerError> {
        let bounds = self.call(move |worker| worker.tab_bounds(window))?;
        Ok(bounds
            .into_iter()
            .map(|(index, bounds)| TabBounds {
                slot: TabSlot { window, index },
                bounds,
            })
            .collect())
    }

    /// All Explorer windows and tabs with their active flag, read with one
    /// `IShellWindows` pass and one UIA active-tab query per window.
    pub fn tab_index_entries(&self) -> Result<Vec<TabIndexEntry>, ExplorerError> {
        self.call(|worker| worker.tab_index_entries())
    }

    /// Screen rectangle of the native `TabView` frame, read through UI
    /// Automation. Used by the desktop tab overlay.
    pub fn tab_view_rect(&self, window: WindowHandle) -> Result<PixelRect, ExplorerError> {
        self.call(move |worker| worker.tab_view_rect(window))
    }

    fn call<T, F>(&self, action: F) -> Result<T, ExplorerError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Worker) -> Result<T, ExplorerError> + Send + 'static,
    {
        let (reply_sender, reply_receiver) = channel::<Result<T, ExplorerError>>();
        let job: Job = Box::new(move |worker| {
            let _ = reply_sender.send(action(worker));
        });

        {
            let guard = self
                .sender
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(sender) = guard.as_ref() else {
                return Err(ExplorerError::WorkerUnavailable);
            };
            sender
                .send(Message::Job(job))
                .map_err(|_| ExplorerError::WorkerUnavailable)?;
        }

        reply_receiver
            .recv()
            .map_err(|_| ExplorerError::WorkerUnavailable)?
    }
}

impl Drop for ExplorerClient {
    fn drop(&mut self) {
        let sender = {
            let mut guard = self
                .sender
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.take()
        };
        if let Some(sender) = sender {
            let _ = sender.send(Message::Shutdown);
        }

        let join = {
            let mut guard = self
                .join
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.take()
        };
        if let Some(join) = join {
            let _ = join.join();
        }
    }
}

impl Explorer for ExplorerClient {
    fn windows(&self) -> Result<Vec<WindowInfo>, ExplorerError> {
        self.call(|worker| worker.windows())
    }

    fn tabs(&self, window: WindowHandle) -> Result<Vec<ObservedTab>, ExplorerError> {
        self.call(move |worker| worker.tabs(window))
    }

    fn active_tab(&self, window: WindowHandle) -> Result<Option<usize>, ExplorerError> {
        self.call(move |worker| worker.active_tab(window))
    }

    fn open_window(&self) -> Result<WindowHandle, ExplorerError> {
        self.call(|worker| worker.open_window())
    }

    fn open_tab(&self, window: WindowHandle) -> Result<TabSlot, ExplorerError> {
        self.call(move |worker| worker.open_tab(window))
    }

    fn navigate(&self, slot: TabSlot, to: &Location) -> Result<(), ExplorerError> {
        let to = to.clone();
        self.call(move |worker| worker.navigate(slot, &to))
    }

    fn activate(&self, slot: TabSlot) -> Result<(), ExplorerError> {
        self.call(move |worker| worker.activate(slot))
    }

    fn close(&self, slot: TabSlot) -> Result<(), ExplorerError> {
        self.call(move |worker| worker.close(slot))
    }

    fn set_bounds(
        &self,
        window: WindowHandle,
        rect: PixelRect,
        placement: Placement,
    ) -> Result<(), ExplorerError> {
        self.call(move |worker| worker.set_bounds(window, rect, placement))
    }

    fn focus_window(&self, window: WindowHandle) -> Result<(), ExplorerError> {
        self.call(move |worker| worker.focus_window(window))
    }

    fn environment(&self) -> Result<Environment, ExplorerError> {
        self.call(|worker| worker.environment())
    }
}
