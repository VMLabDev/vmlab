//! The step that opens the built-in programs of macOS 27.3.1 once (card
//! #3772), for the caches that the guest fills on its disk.
//!
//! No program costs the build a boot: one that does not open is a warning.
//! A blank icon in the two places with many of them is not kept: the guest
//! stores a placeholder like a finished icon.

use std::time::Duration;

use tokio::time::Instant;

use super::{Account, Guest, Setup, guest, screen};

/// A program, and what the build looks at in its window.
struct App {
    name: &'static str,
    /// What it opens, see `guest/app-open.sh`.
    opens: &'static str,
    /// The pages to press, from the corner of the window.
    pages: &'static [(i32, i32)],
    /// The middles of its icons, from the corner of the window, and half the
    /// side of the square that is looked at.
    icons: Option<(fn() -> Vec<(i32, i32)>, u32)>,
}

/// General, Appearance, Desktop & Dock and Displays.
const PAGES: [(i32, i32); 4] = [(110, 346), (110, 410), (110, 442), (110, 474)];

/// The three rows of six that a new window of Finder shows.
fn finder_icons() -> Vec<(i32, i32)> {
    let row = |y| (0..6).map(move |x| (243 + 119 * x, 109 + 116 * y));
    (0..3).flat_map(row).collect()
}

/// The side bar of System Settings, whose icons are in two groups.
fn settings_icons() -> Vec<(i32, i32)> {
    let group = |first: i32, count| (0..count).map(move |row| (29, first + 32 * row));
    group(173, 5).chain(group(346, 9)).collect()
}

/// All places are those of 27.3.1 with its first sizes of the windows.
const APPS: [App; 7] = [
    App {
        name: "Finder",
        opens: "/Applications",
        pages: &[],
        icons: Some((finder_icons, 18)),
    },
    App {
        name: "System Settings",
        opens: "",
        pages: &PAGES,
        icons: Some((settings_icons, 8)),
    },
    plain("Safari", ""),
    plain("Preview", "picture"),
    plain("Terminal", ""),
    plain("Calculator", ""),
    plain("TextEdit", ""),
];

const fn plain(name: &'static str, opens: &'static str) -> App {
    App {
        name,
        opens,
        pages: &[],
        icons: None,
    }
}

/// This many looks in a row that show the same picture say that a window is
/// drawn.
const STILL: usize = 4;
/// The most pixels that change in a picture that stays the same: a cursor.
const CHANGED: usize = 400;

impl Setup<'_> {
    /// Open each program, wait until its window is drawn, and close it. When
    /// a place then shows a blank icon, the store of icons is emptied, so
    /// that the guest draws them anew and no placeholder stays on the disk.
    pub(super) async fn open_apps(&self, guest: &Guest, account: &Account, until: Instant) {
        let mut blank = Vec::new();
        for app in &APPS {
            if Instant::now() >= until {
                (self.log)(format!(
                    "warning: macos-m1: the time for the programs is over before \"{}\"\n",
                    app.name
                ));
                break;
            }
            let began = Instant::now();
            match self.open_app(guest, account, app, until, &mut blank).await {
                Some(drawn) => (self.log)(format!(
                    "macos-m1: \"{}\" is drawn after {} s and was open for {} s\n",
                    app.name,
                    drawn.as_secs(),
                    began.elapsed().as_secs()
                )),
                None => (self.log)(format!(
                    "warning: macos-m1: \"{}\" showed no window\n",
                    app.name
                )),
            }
        }
        if !blank.is_empty() {
            (self.log)(format!(
                "warning: macos-m1: icons without a picture in {}: the store of icons is \
                 emptied\n",
                blank.join(" and ")
            ));
            self.empty_icons(guest, "again").await;
        }
    }

    /// One program. Returns the time to its drawn window.
    async fn open_app(
        &self,
        guest: &Guest,
        account: &Account,
        app: &App,
        until: Instant,
        blank: &mut Vec<String>,
    ) -> Option<Duration> {
        let times = &self.rig.times;
        let began = Instant::now();
        let until = until.min(began + times.app);
        let user = &account.user[..];
        let opened = guest
            .run(&guest::APP_OPEN, &[user, app.name, app.opens], None)
            .await;
        let window = match opened.exit_code {
            0 => self.window(guest, user, app, until).await,
            _ => None,
        };
        let drawn = match window {
            Some(_) => {
                self.still(guest, until).await;
                Some(began.elapsed())
            }
            None => None,
        };
        if let Some((x, y)) = window {
            let at = |(right, down): (i32, i32)| {
                let place = |from: i32, more: i32| u32::try_from(from + more).unwrap_or(0);
                (place(x, right), place(y, down))
            };
            if let Some((icons, half)) = app.icons {
                let places: Vec<_> = icons().into_iter().map(at).collect();
                if let Some(count) = self.blank_icons(guest, &places, half, until).await {
                    blank.push(format!("\"{}\" ({count} of {})", app.name, places.len()));
                }
            }
            for page in app.pages {
                guest.click(at(*page)).await;
                self.still(guest, until).await;
            }
        }
        self.close_app(guest, user, app).await;
        drawn
    }

    /// The corner of the front window of `app`, once it is there.
    async fn window(
        &self,
        guest: &Guest,
        user: &str,
        app: &App,
        until: Instant,
    ) -> Option<(i32, i32)> {
        loop {
            let seen = guest
                .run(&guest::APP_WINDOW, &[user, app.name], None)
                .await;
            if seen.exit_code == 0 {
                let text = String::from_utf8_lossy(&seen.stdout).into_owned();
                let mut words = text.split_whitespace().map(str::parse);
                if let (Some(Ok(x)), Some(Ok(y))) = (words.next(), words.next()) {
                    return Some((x, y));
                }
            }
            if Instant::now() >= until {
                return None;
            }
            tokio::time::sleep(self.rig.times.poll).await;
        }
    }

    /// Wait until [`STILL`] looks in a row show the same picture.
    async fn still(&self, guest: &Guest, until: Instant) {
        let (mut last, mut same) = (None::<image::RgbImage>, 0);
        while same < STILL && Instant::now() < until {
            tokio::time::sleep(self.rig.times.app_look).await;
            let Some(image) = guest.picture().await else {
                continue;
            };
            let calm = last
                .as_ref()
                .is_some_and(|last| screen::changed(last, &image) <= CHANGED);
            same = if calm { same + 1 } else { 0 };
            last = Some(image);
        }
    }

    /// How many of `places` never got a picture. `None` when all have one.
    async fn blank_icons(
        &self,
        guest: &Guest,
        places: &[(u32, u32)],
        half: u32,
        until: Instant,
    ) -> Option<usize> {
        loop {
            // Without a picture of the screen nothing says that the icons
            // are good.
            let count = match guest.picture().await {
                Some(image) => screen::blank_icons(&image, places, half),
                None => places.len(),
            };
            if count == 0 {
                return None;
            }
            if Instant::now() >= until {
                return Some(count);
            }
            tokio::time::sleep(self.rig.times.app_look).await;
        }
    }

    /// Close the windows of Finder, which runs always, or quit the program.
    async fn close_app(&self, guest: &Guest, user: &str, app: &App) {
        if app.name != "Finder" {
            let closed = guest.run(&guest::APP_CLOSE, &[user, app.name], None).await;
            if closed.exit_code != 0 {
                (self.log)(format!(
                    "warning: macos-m1: \"{}\" did not close\n",
                    app.name
                ));
            }
            return;
        }
        for _ in 0..3 {
            if let Ok(display) = guest.display() {
                let _ = display.send_keys("meta-w").await;
            }
            tokio::time::sleep(self.rig.times.app_look).await;
            let left = guest
                .run(&guest::APP_WINDOW, &[user, app.name], None)
                .await;
            if left.exit_code != 0 {
                return;
            }
        }
    }
}
