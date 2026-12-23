//! Worker cursor over the shared library. One batch owns at most 16 jobs and
//! 32 KiB of system and path bytes, including up to four faces per game.
use pocket_ui::library::System;
use std::path::PathBuf;
use std::sync::Arc;

pub struct Batches {
    pub catalog: Arc<Vec<System>>,
    focus: Option<(usize, usize)>,
    order: usize,
    offset: usize,
    faces: usize,
    path: Option<PathBuf>,
}

impl Batches {
    pub fn new(catalog: Arc<Vec<System>>, path: Option<PathBuf>, faces: usize) -> Self {
        Self {
            catalog,
            path,
            focus: None,
            order: 0,
            offset: 0,
            faces,
        }
    }

    #[cfg(test)]
    pub fn fake(games: Vec<(String, PathBuf)>) -> Self {
        let mut catalog = Vec::<System>::new();
        for (name, path) in games {
            if catalog.last().is_none_or(|s| s.name != name) {
                catalog.push(System {
                    name,
                    fullname: String::new(),
                    emulator: None,
                    core: None,
                    emulators: Vec::new(),
                    parts: Vec::new(),
                    games: Vec::new(),
                });
            }
            catalog.last_mut().unwrap().games.push(pocket_ui::library::Game { name: String::new(), path });
        }
        Self::new(Arc::new(catalog), None, 1)
    }

    pub fn next(&mut self) -> Option<Vec<(String, PathBuf)>> {
        if let Some(path) = self.path.take() {
            self.focus = self
                .catalog
                .iter()
                .enumerate()
                .find_map(|(i, s)| s.games.iter().position(|g| g.path == path).map(|j| (i, j)));
        }
        let (first, center) = self.focus.unwrap_or((0, 0));
        let mut batch = Vec::new();
        let mut bytes = 0;
        while self.order < self.catalog.len() {
            let i = if self.order == 0 {
                first
            } else if self.order <= first {
                self.order - 1
            } else {
                self.order
            };
            let system = &self.catalog[i];
            let n = system.games.len();
            if self.offset >= n {
                self.order += 1;
                self.offset = 0;
                if !batch.is_empty() {
                    break;
                }
                continue;
            }
            let pos = if i != first {
                self.offset
            } else if self.offset % 2 == 0 {
                (center + self.offset / 2) % n
            } else {
                (center + n - self.offset.div_ceil(2)) % n
            };
            let path = &system.games[pos].path;
            let cost = self.faces * (system.name.len() + path.as_os_str().len());
            if cost > 32768 {
                self.offset += 1;
                continue;
            }
            if bytes + cost > 32768 || (batch.len() + 1) * self.faces > 16 {
                break;
            }
            bytes += cost;
            self.offset += 1;
            batch.push((system.name.clone(), path.clone()));
        }
        (!batch.is_empty()).then_some(batch)
    }
}

#[test]
fn visible_game_then_neighbors_then_system_then_rest_with_bounded_jobs() {
    let games: Vec<_> = (0..60)
        .map(|i| (if i < 8 { "gb" } else { "gba" }.into(), PathBuf::from(format!("{i}-{}.gba", "g".repeat(2400)))))
        .collect();
    let mut batches = Batches::fake(games.clone());
    batches.path = Some(games[25].1.clone());
    batches.faces = 4;
    let mut order = Vec::new();
    while let Some(batch) = batches.next() {
        assert!(batch.len() * 4 <= 16);
        assert!(batch.iter().map(|(s, p)| 4 * (s.len() + p.as_os_str().len())).sum::<usize>() <= 32768);
        order.extend(batch);
    }
    assert_eq!(order.len(), 60);
    assert_eq!(order.iter().collect::<std::collections::HashSet<_>>().len(), 60);
    assert!(order.iter().take(5).eq([25, 24, 26, 23, 27].iter().map(|&i| &games[i])));
    assert!(order[..52].iter().all(|(s, _)| s == "gba"));
}
