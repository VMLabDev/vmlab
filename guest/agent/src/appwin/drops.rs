//! Files dropped on an app window (AC10, U9), the portable half: the order
//! drops run in, the folder the shell's data object is made of,
//! where on the window the drop lands, and the mouse message that keeps OLE's
//! drag loop turning. The Windows half is `windows/appwin/drop_files.rs`.

use std::collections::VecDeque;

use super::lines::FromHelper;

/// Requests sent to the helper, retained by the agent until it answers.
/// The helper runs drops in order, including repeated drops on one window.
#[derive(Default)]
pub struct PendingDrops(VecDeque<(u64, Vec<String>)>);

impl PendingDrops {
    pub fn push(&mut self, id: u64, paths: Vec<String>) {
        self.0.push_back((id, paths));
    }

    pub fn answered(&mut self, id: u64) -> bool {
        if self.0.front().is_some_and(|(window, _)| *window == id) {
            self.0.pop_front();
            return true;
        }
        false
    }

    pub fn cancel<'a>(
        &'a mut self,
        reason: &str,
        mut remove_files: impl FnMut(Vec<String>) + 'a,
    ) -> impl Iterator<Item = FromHelper> + 'a {
        let reason = reason.to_owned();
        self.0.drain(..).map(move |(id, paths)| {
            remove_files(paths);
            FromHelper::Dropped {
                id,
                ok: false,
                detail: reason.clone(),
            }
        })
    }
}

/// Drops run one at a time, as there is one cursor, and in the order they
/// came. A drop that comes while another runs waits for it: a person drops
/// two files one after the other faster than a drag ends (C13).
#[derive(Debug)]
pub struct DropQueue<T> {
    running: Option<u64>,
    waiting: VecDeque<(u64, T)>,
}

impl<T> Default for DropQueue<T> {
    fn default() -> Self {
        Self {
            running: None,
            waiting: VecDeque::new(),
        }
    }
}

impl<T> DropQueue<T> {
    /// A new drop on window `id`: given back to start now when none runs,
    /// else kept, and `Err` with the window whose drop runs.
    pub fn arrive(&mut self, id: u64, drop: T) -> Result<(u64, T), u64> {
        match self.running {
            None => {
                self.running = Some(id);
                Ok((id, drop))
            }
            Some(running) => {
                self.waiting.push_back((id, drop));
                Err(running)
            }
        }
    }

    /// The running drop ended: the next one to start, if any waits.
    pub fn finished(&mut self) -> Option<(u64, T)> {
        self.running = None;
        let next = self.waiting.pop_front()?;
        self.running = Some(next.0);
        Some(next)
    }

    /// The window whose drop runs.
    pub fn running(&self) -> Option<u64> {
        self.running
    }
}

/// The one folder that holds every path. The shell's data object is made of
/// that folder's item id and one single-level id per file in it: absolute
/// ids with no folder give an object that offers no format at all, so no
/// window takes the drop (C13).
pub fn drop_folder(paths: &[String]) -> Result<String, String> {
    let mut folder: Option<&str> = None;
    for path in paths {
        let Some((parent, name)) = path.rsplit_once('\\') else {
            return Err(format!("{path} names no folder"));
        };
        if name.is_empty() {
            return Err(format!("{path} names no file"));
        }
        match folder {
            None => folder = Some(parent),
            Some(first) if first.eq_ignore_ascii_case(parent) => {}
            Some(first) => {
                return Err(format!(
                    "{path} is not in {first}, as the drop's first file is"
                ));
            }
        }
    }
    folder
        .map(str::to_string)
        .ok_or_else(|| "a drop names no file".into())
}

/// How many points across and down [`drop_points`] tries inside a window.
pub const DROP_GRID: i32 = 5;

/// The points a drop on a window may land on, in the order to try them: the
/// asked point first, then a grid over the window's client area, the nearest
/// to the asked point first. The helper takes the first that is the window's
/// own and not a popup over it (Notepad's first-run tip covers its middle,
/// C13). `client` is left, top, right, bottom in desktop pixels.
pub fn drop_points(asked: (i32, i32), client: (i32, i32, i32, i32)) -> Vec<(i32, i32)> {
    let (left, top, right, bottom) = client;
    let (width, height) = ((right - left).max(1), (bottom - top).max(1));
    let mut grid: Vec<(i32, i32)> = (0..DROP_GRID)
        .flat_map(|row| {
            (0..DROP_GRID).map(move |col| {
                (
                    left + width * (2 * col + 1) / (2 * DROP_GRID),
                    top + height * (2 * row + 1) / (2 * DROP_GRID),
                )
            })
        })
        .filter(|&p| p != asked)
        .collect();
    let distance = |(x, y): (i32, i32)| {
        let (dx, dy) = (i64::from(x - asked.0), i64::from(y - asked.1));
        dx * dx + dy * dy
    };
    grid.sort_by_key(|&p| distance(p));
    let mut points = vec![asked];
    points.extend(grid);
    points
}

/// The `lParam` of a mouse message at `x`, `y`: x in the low word and y in
/// the high word, each a signed 16-bit value.
pub fn mouse_lparam(x: i32, y: i32) -> isize {
    let low = u32::from(x as i16 as u16);
    let high = u32::from(y as i16 as u16);
    ((high << 16) | low) as i32 as isize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_out_of_order_answer_leaves_pending_drops_in_order() {
        let mut pending = PendingDrops::default();
        pending.push(1, vec!["first".into()]);
        pending.push(2, vec!["second".into()]);

        assert!(!pending.answered(2));
        assert!(pending.answered(1));
        assert!(pending.answered(2));
        assert!(!pending.answered(2));
    }

    #[test]
    fn helper_exit_replies_to_three_unanswered_drops_and_cleans_their_files() {
        let mut pending = PendingDrops::default();
        pending.push(1, vec!["already-dropped".into()]);
        pending.push(1, vec!["running".into()]);
        pending.push(1, vec!["waiting-first".into()]);
        pending.push(2, vec!["waiting-second".into()]);
        assert!(pending.answered(1));

        let reason = "the capture helper ended";
        let mut removed = Vec::new();
        let replies: Vec<_> = pending
            .cancel(reason, |paths| removed.extend(paths))
            .collect();
        assert_eq!(removed, ["running", "waiting-first", "waiting-second"]);
        assert_eq!(
            replies,
            [1, 1, 2].map(|id| FromHelper::Dropped {
                id,
                ok: false,
                detail: reason.into(),
            })
        );
        assert!(pending.cancel(reason, |_| unreachable!()).next().is_none());
    }

    #[test]
    fn a_drop_that_comes_while_another_runs_waits_and_starts_after_it() {
        let mut queue = DropQueue::default();
        assert_eq!(queue.arrive(1, "first"), Ok((1, "first")));
        assert_eq!(queue.arrive(2, "second"), Err(1));
        assert_eq!(queue.arrive(3, "third"), Err(1));
        assert_eq!(queue.running(), Some(1));
        assert_eq!(queue.finished(), Some((2, "second")));
        assert_eq!(queue.running(), Some(2));
        assert_eq!(queue.finished(), Some((3, "third")));
        assert_eq!(queue.finished(), None);
        assert_eq!(queue.running(), None);
        assert_eq!(queue.arrive(4, "fourth"), Ok((4, "fourth")));
    }

    #[test]
    fn the_data_object_is_made_of_the_folder_of_the_files() {
        let paths = vec![
            r"C:\Users\dev\Downloads\vmlab-drops\3-17\sample.txt".to_string(),
            r"c:\users\dev\downloads\vmlab-drops\3-17\sample (2).txt".to_string(),
        ];
        assert_eq!(
            drop_folder(&paths).unwrap(),
            r"C:\Users\dev\Downloads\vmlab-drops\3-17"
        );
    }

    #[test]
    fn files_of_two_folders_or_none_make_no_data_object() {
        let two = vec![r"C:\a\x.txt".to_string(), r"C:\b\y.txt".to_string()];
        assert!(drop_folder(&two).unwrap_err().contains(r"not in C:\a"));
        assert!(drop_folder(&[]).is_err());
        assert!(drop_folder(&["x.txt".to_string()]).is_err());
        assert!(drop_folder(&[r"C:\a\".to_string()]).is_err());
    }

    #[test]
    fn the_asked_point_comes_first_then_the_grid_nearest_first() {
        let points = drop_points((50, 50), (0, 0, 100, 100));
        assert_eq!(points[0], (50, 50));
        // The grid's own middle is the asked point, tried once.
        assert_eq!(points.len(), (DROP_GRID * DROP_GRID) as usize);
        assert_eq!(points.iter().filter(|&&p| p == (50, 50)).count(), 1);
        let near = [(50, 30), (30, 50), (70, 50), (50, 70)];
        assert!(points[1..5].iter().all(|p| near.contains(p)), "{points:?}");
        // The corners come last, and every point is inside the client area.
        assert!(
            points[points.len() - 4..]
                .iter()
                .all(|&(x, y)| (x == 10 || x == 90) && (y == 10 || y == 90))
        );
        assert!(
            points
                .iter()
                .all(|&(x, y)| (0..100).contains(&x) && (0..100).contains(&y))
        );
    }

    #[test]
    fn a_point_below_a_popup_over_the_middle_is_on_the_list() {
        // Notepad at 150 %: the window (77,77)-(845,571), its first-run tip
        // (284,136)-(817,380) over the middle, where the viewer drops.
        let points = drop_points((461, 320), (85, 140, 837, 563));
        let below = points
            .iter()
            .position(|&(x, y)| !((284..817).contains(&x) && (136..380).contains(&y)))
            .unwrap();
        assert!(below <= 4, "{points:?}");
    }

    #[test]
    fn a_mouse_lparam_holds_signed_words() {
        assert_eq!(mouse_lparam(10, 20), (20 << 16 | 10) as isize);
        assert_eq!(mouse_lparam(-1, 0), 0xffff);
        assert_eq!(mouse_lparam(0, -1), 0xffff_0000_u32 as i32 as isize);
    }
}
