//! Part of the pocket-ui binary: Mystery Box 5-minute discovery mode (`pocket_ui::mystery_box`).
//!
//! Draws strictly unplayed games via `Index::mystery_box_pick`, shows a crisp reveal card before launch, sends a
//! gentle one-time 5-minute reminder without ever stopping gameplay, and presents the 3-way exit sheet
//! (`Favourite` / `Keep playing` / `Next Mystery Box`) on return.

use std::path::PathBuf;
use std::time::Instant;

use pocket_ui::curator;
use pocket_ui::curator::surprise::Rng;
use pocket_ui::gfx::{mix, Canvas};
use pocket_ui::library_meta::Status;
use pocket_ui::mystery_box::{self, ExitChoice, Overlay, Session};
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::shelf::Item;
use pocket_ui::shelf_space::ShelfSpace;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;
use pocket_ui::type_scale;

use super::{stripe, App, Running, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD};

impl App {
    /// Whether the Mystery Box overlay (reveal or 3-way exit sheet) is currently in front on the shelf.
    pub(crate) fn mystery_box_open(&self) -> bool {
        self.mystery_overlay.is_some() && self.running.is_none()
    }

    /// Hashable UI state mark for repaint/sound tracking (`app_where`).
    pub(crate) fn mystery_box_mark(&self) -> Option<(u8, usize, PathBuf)> {
        match self.mystery_overlay.as_ref()? {
            Overlay::Reveal { path, .. } => Some((1, 0, path.clone())),
            Overlay::Exit { path, sel, .. } => Some((2, *sel, path.clone())),
        }
    }

    /// Whether Mystery Box is offered on this shelf (disabled in Kids Mode and on empty libraries).
    pub(crate) fn mystery_box_available(&self) -> bool {
        mystery_box::available(self.kids_live(), self.systems.iter().any(|s| !s.games.is_empty()))
    }

    /// Count of distinct unplayed games eligible for Mystery Box, when the Curator index is ready.
    pub(crate) fn mystery_box_unplayed_count(&self) -> Option<usize> {
        let ix = self.curator.index.as_ref()?;
        let allowed = |g: usize| {
            ix.catalog
                .games
                .get(g)
                .is_some_and(|f| {
                    self.curator_item(g).is_some()
                        && !self.library.is_hidden(&f.path)
                        && pocket_ui::shelf::recent_shown(&f.system, &self.hidden)
                })
        };
        let heavy = |g: usize| ix.catalog.games.get(g).is_some_and(|f| pocket_ui::system_notes::note(&f.system).is_some());
        let offer = curator::justplay::Offer { allowed: &allowed, heavy: &heavy };
        Some(ix.mystery_box_unplayed_count(&offer))
    }

    /// Picks one strictly unplayed game via `Index::mystery_box_pick`, excluding `skip_paths`.
    fn mystery_box_pick(&mut self, skip_paths: &[PathBuf]) -> Option<(String, String, String, PathBuf, u32)> {
        let Some(ix) = self.curator.index.clone() else {
            self.toast = Some(("Getting ready…".into(), Instant::now()));
            return None;
        };
        let mut rng = self.curator.rng.take().unwrap_or_else(|| {
            let seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(1, |d| d.as_nanos() as u64);
            Rng::new(seed)
        });
        let at = |g: usize| ix.catalog.games.get(g).and_then(|f| Some((f, self.curator_item(g)?)));
        let allowed = |g: usize| {
            at(g).is_some_and(|(f, _)| {
                !self.library.is_hidden(&f.path) && pocket_ui::shelf::recent_shown(&f.system, &self.hidden)
            })
        };
        let heavy = |g: usize| ix.catalog.games.get(g).is_some_and(|f| pocket_ui::system_notes::note(&f.system).is_some());
        let host = std::path::Path::new(super::host_bin()).exists();
        let mut startable = |g: usize| {
            at(g).is_some_and(|(f, _)| {
                let file_ok = pocket_ui::library_cache::missing_game(&f.name, &f.path).is_none()
                    && pocket_ui::library_cache::empty_game(&f.name, &f.path).is_none();
                file_ok
                    && self
                        .systems
                        .iter()
                        .find(|s| pocket_ui::region_pairs::same_shelf(&s.name, &f.system))
                        .is_some_and(|sys| {
                            if sys.emulators.is_empty() {
                                return true;
                            }
                            let (emulator, core) = self.route(sys, Some(&f.path), host);
                            pocket_ui::emu_choice::installed(
                                &pocket_ui::emu_choice::Runner::new(&emulator, &core),
                                &f.system,
                                |p| p.exists(),
                            )
                        })
            })
        };
        let offer = curator::justplay::Offer { allowed: &allowed, heavy: &heavy };
        let picked = ix.mystery_box_pick(&mut rng, &offer, skip_paths, &mut startable);
        self.curator.rng = Some(rng);
        match picked {
            Ok(game) => {
                let Item::Game(s, g) = self.curator_item(game)? else { return None };
                let sys = &self.systems[s];
                let entry = &sys.games[g];
                println!("mystery box: picked {} ({})", entry.name, sys.name);
                Some((
                    sys.name.clone(),
                    sys.fullname.clone(),
                    entry.name.clone(),
                    entry.path.clone(),
                    stripe(&sys.name),
                ))
            }
            Err(curator::justplay::Miss::NoGames) => {
                self.warn("No games here yet. Add a game first");
                None
            }
            Err(curator::justplay::Miss::NoUnplayed) => {
                self.toast = Some((mystery_box::ALL_PLAYED_NOTE.into(), Instant::now()));
                None
            }
            Err(curator::justplay::Miss::NothingStarts) => {
                self.notice = Some(super::Notice::new(
                    "None of the games tried would start. Their files may be gone from the card.",
                ));
                None
            }
        }
    }

    /// Opens Mystery Box from Curator or Just Play (Y), drawing an unplayed game into the reveal overlay.
    pub(crate) fn mystery_box_open_fresh(&mut self) {
        if !self.mystery_box_available() {
            return;
        }
        self.mystery_box_draw_next(Vec::new());
    }

    /// Draws the next unplayed game excluding `seen`, opening `Overlay::Reveal` or returning cleanly if none left.
    fn mystery_box_draw_next(&mut self, mut seen: Vec<PathBuf>) {
        let Some((system, system_name, name, path, accent)) = self.mystery_box_pick(&seen) else {
            self.mystery_overlay = None;
            return;
        };
        if !seen.contains(&path) {
            seen.push(path.clone());
        }
        self.mystery_overlay = Some(Overlay::Reveal {
            system,
            system_name,
            name,
            path,
            stripe: accent,
            seen,
        });
    }

    /// Starts the game currently shown in `Overlay::Reveal` as a 5-minute Mystery Box trial.
    fn mystery_box_launch_reveal(&mut self) {
        let Some(Overlay::Reveal {
            system,
            system_name,
            name,
            path,
            stripe: accent,
            seen,
        }) = self.mystery_overlay.take()
        else {
            return;
        };
        let was_in_recents = self.recents.list.iter().any(|r| r.path == path);
        self.mystery_session = Some(Session::new(
            system.clone(),
            system_name,
            name.clone(),
            path.clone(),
            accent,
            Instant::now(),
            seen,
            was_in_recents,
        ));
        self.toast = Some((format!("Starting {name}"), Instant::now()));
        self.launch(system, name, path);
        self.mystery_box_drop_unstarted();
    }

    /// Forgets a try whose game did not start (`Session::is_on`): refused at once, or failed or cancelled on the way.
    fn mystery_box_drop_unstarted(&mut self) {
        use pocket_ui::notice::Go;
        let Some(session) = &self.mystery_session else { return };
        let running = self.running.as_ref().map(|r| r.path.as_path());
        let starting = self.pending_launch.as_ref().map(|p| p.run.path.as_path());
        let asked = self.notice.as_ref().and_then(|n| n.leads_to()).and_then(|go| match go {
            Go::ClockFirst { path, .. } | Go::Unprotected { path, .. } | Go::Import { path, .. } => Some(path.as_path()),
            _ => None,
        });
        if !session.is_on(running, starting, asked) {
            self.mystery_session = None;
        }
    }

    /// Every turn of the event loop: a try whose start came to nothing is forgotten; while its game runs, sends the gentle
    /// one-time 5-minute reminder (never force-stopping gameplay).
    pub(crate) fn mystery_box_tick(&mut self, now: Instant) -> Option<Instant> {
        self.mystery_box_drop_unstarted();
        let running = self.running.as_ref()?;
        let session = self.mystery_session.as_mut()?;
        if session.path != running.path {
            return None;
        }
        if session.mark_nudged(now) {
            if running.hosted() {
                super::control::pocket_core(&format!(
                    "note {}",
                    pocket_ui::i18n::tr(mystery_box::NUDGE_TEXT)
                ));
            }
            return None;
        }
        session.next_nudge_at()
    }

    /// Hook called near the end of `game_exited`: opens the 3-way discovery sheet unless a higher-priority condition
    /// (failed start, crash/save notice, Kids Mode, or cartridge power-off) wins.
    pub(crate) fn mystery_box_game_exited(
        &mut self,
        run: &Running,
        secs: u64,
        never_started: bool,
        has_notice: bool,
        poweroff: bool,
    ) {
        let Some(session) = self.mystery_session.take() else { return };
        if session.path != run.path {
            return;
        }
        if !never_started && !self.kids_live() {
            self.mystery_box_onto_shelf(&session.path, &session.name, secs);
        }
        if !mystery_box::should_open_exit_sheet(never_started, has_notice, self.kids_live(), poweroff) {
            return;
        }
        self.mystery_overlay = Some(Overlay::Exit {
            system: session.system,
            system_name: session.system_name,
            name: session.name,
            path: session.path,
            stripe: session.stripe,
            secs,
            sel: 0,
            seen: session.seen,
            was_in_recents: session.was_in_recents,
        });
    }

    /// A try of five minutes or more puts its game onto a free place of the Shelf space shelf (`shelf_after_try`), once,
    /// as the game ends; a line says so. The selection stays on what it was on.
    fn mystery_box_onto_shelf(&mut self, path: &std::path::Path, name: &str, secs: u64) {
        let Some(next) = mystery_box::shelf_after_try(&self.shelf_space, path, secs) else { return };
        // What the write says about itself is not needed: the file is read back.
        #[allow(clippy::let_unit_value)]
        let _ = next.save(&self.data_dir);
        // Read back: a card that refused the file keeps the shelf as it was, on the screen as after the next start.
        if !ShelfSpace::load(&self.data_dir).shelf.iter().any(|p| p == path) {
            eprintln!("mystery box: {name} not put on the shelf, shelf_space.json was not saved");
            return;
        }
        self.shelf_space = next;
        let at = self.items.get(self.sel).copied();
        self.rebuild();
        if let Some(i) = at.and_then(|at| self.items.iter().position(|x| *x == at)) {
            self.sel = i;
            self.prev_sel = i;
        }
        self.cabinet.clear_scroll();
        self.toast = Some((format!("{name} is on the shelf now"), Instant::now()));
        self.request_redraw();
    }

    /// Handles gamepad/keyboard input while the Mystery Box reveal or exit sheet is open.
    pub(crate) fn mystery_box_input(&mut self, b: Button) {
        let Some(overlay) = self.mystery_overlay.clone() else { return };
        match overlay {
            Overlay::Reveal { seen, .. } => {
                if b == CANCEL {
                    self.mystery_overlay = None;
                } else if b == CONFIRM {
                    self.mystery_box_launch_reveal();
                } else if matches!(b, Button::Right | Button::West | Button::North) {
                    self.mystery_box_draw_next(seen);
                }
            }
            Overlay::Exit {
                system,
                name,
                path,
                secs,
                mut sel,
                seen,
                was_in_recents,
                ..
            } => {
                let n = ExitChoice::ALL.len();
                if b == CANCEL {
                    self.mystery_overlay = None;
                    return;
                }
                match b {
                    Button::Up => {
                        sel = (sel + n - 1) % n;
                        if let Some(Overlay::Exit { sel: s, .. }) = self.mystery_overlay.as_mut() {
                            *s = sel;
                        }
                    }
                    Button::Down => {
                        sel = (sel + 1) % n;
                        if let Some(Overlay::Exit { sel: s, .. }) = self.mystery_overlay.as_mut() {
                            *s = sel;
                        }
                    }
                    _ if b == CONFIRM => {
                        let choice = ExitChoice::from_index(sel);
                        self.mystery_overlay = None;
                        match choice {
                            ExitChoice::Favourite => {
                                let starred = self.favorites.set_saved(&system, &name, &path, true);
                                let _ = self.library.set_status(&path, Status::Playing);
                                self.curator.touch();
                                self.rebuild();
                                match starred {
                                    Ok(_) => self.toast = Some(("Added to Favourites".into(), Instant::now())),
                                    Err(e) => self.favorite_not_saved(&e),
                                }
                            }
                            ExitChoice::KeepPlaying => {
                                // Resume immediately as a normal session (no Mystery Box timer).
                                self.launch(system, name, path);
                            }
                            ExitChoice::NextBox => {
                                // Short-peek hygiene: a quick peek (< 2 min) followed by Next Mystery Box does not
                                // clutter Continue or mark the game as actively Playing.
                                if !mystery_box::keep_in_continue(choice, secs) {
                                    if !was_in_recents {
                                        self.recents.list.retain(|r| r.path != path);
                                        self.recents.save_soon();
                                    }
                                    let _ = self.library.set_status(&path, Status::NotStarted);
                                    self.curator.touch();
                                    self.rebuild();
                                }
                                self.mystery_box_draw_next(seen);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// Paints the Mystery Box reveal card or post-game 3-way exit sheet cleanly at every resolution and text size.
    pub(crate) fn paint_mystery_box(&mut self, c: &mut Canvas) {
        let Some(overlay) = self.mystery_overlay.clone() else { return };
        let p = pal();
        c.clear(p.void);
        self.status_pill(c);

        let pad = NU_PAD;
        let sheet_w = (c.w - 2 * pad).min(1160);
        let x = (c.w - sheet_w) / 2;
        // Always start strictly below the top status pill (never overlaps the clock on any screen size).
        let safe_top = pocket_ui::kit::header_bottom(c.h).max(96) + 12;
        let hints_top = pocket_ui::kit::hint_bar_top(c.h) - 18;
        let avail_total = (hints_top - safe_top).max(240);
        let compact = avail_total < 420;

        match overlay {
            Overlay::Reveal {
                system,
                system_name,
                name,
                path,
                stripe: accent,
                ..
            } => {
                let gap = if compact { 12 } else { 18 };
                let header_gap = if compact { 16 } else { 26 };
                let header_h = self.mystery_header_height(compact);
                let rows = [
                    ("Start 5-minute try", "Play with a gentle reminder at 5 minutes. Never forces you out."),
                    ("Draw another", "Pick a different unplayed game from your shelf."),
                ];
                let max_row_h = ((avail_total - header_h - header_gap - gap) / 2).clamp(64, 150);
                let row_heights: Vec<i32> = rows
                    .iter()
                    .map(|(label, sub)| self.measure_mystery_row(sheet_w, max_row_h, label, sub, compact))
                    .collect();
                let stack_h = header_h + header_gap + row_heights.iter().sum::<i32>() + gap;
                let top = safe_top + ((avail_total - stack_h).max(0) / 3);

                self.paint_mystery_header(
                    c,
                    (x, top, sheet_w, header_h),
                    &system,
                    &system_name,
                    &name,
                    &path,
                    accent,
                    "From your unplayed shelf · 5-minute try",
                    compact,
                );
                let mut y = top + header_h + header_gap;
                for (i, ((label, sub), &rh)) in rows.iter().zip(&row_heights).enumerate() {
                    let selected = i == 0;
                    self.paint_mystery_action_row(
                        c,
                        (x, y, sheet_w, rh),
                        accent,
                        label,
                        sub,
                        selected,
                        compact,
                    );
                    self.hits.button(
                        Area::new(x, y, sheet_w, rh),
                        if i == 0 { CONFIRM } else { Button::Right },
                    );
                    y += rh + gap;
                }
                self.nu_hints(c, &[("A", "Start"), (">", "Another"), ("B", "Back")]);
            }
            Overlay::Exit {
                system,
                system_name,
                name,
                path,
                stripe: accent,
                secs,
                sel,
                ..
            } => {
                let played = mystery_box::played_label(secs);
                let gap = if compact { 10 } else { 14 };
                let header_gap = if compact { 14 } else { 22 };
                let header_h = self.mystery_header_height(compact);
                let max_row_h = ((avail_total - header_h - header_gap - 2 * gap) / 3).clamp(54, 136);
                let row_heights: Vec<i32> = ExitChoice::ALL
                    .iter()
                    .map(|ch| self.measure_mystery_row(sheet_w, max_row_h, ch.label(), ch.subtitle(), compact))
                    .collect();
                let stack_h = header_h + header_gap + row_heights.iter().sum::<i32>() + 2 * gap;
                let top = safe_top + ((avail_total - stack_h).max(0) / 3);

                self.paint_mystery_header(
                    c,
                    (x, top, sheet_w, header_h),
                    &system,
                    &system_name,
                    &name,
                    &path,
                    accent,
                    &played,
                    compact,
                );
                let mut y = top + header_h + header_gap;
                for (i, (choice, &rh)) in ExitChoice::ALL.iter().zip(&row_heights).enumerate() {
                    let selected = i == sel;
                    self.paint_mystery_action_row(
                        c,
                        (x, y, sheet_w, rh),
                        accent,
                        choice.label(),
                        choice.subtitle(),
                        selected,
                        compact,
                    );
                    self.hits.row(Area::new(x, y, sheet_w, rh), i);
                    y += rh + gap;
                }
                let avg_step = (row_heights.first().copied().unwrap_or(72) + gap) as f32;
                self.hits.list(sel, ExitChoice::ALL.len(), 0.0, avg_step);
                self.nu_hints(c, &[("A", "Choose"), ("B", "Back to shelf")]);
            }
        }
    }

    fn mystery_header_height(&self, compact: bool) -> i32 {
        let thumb_h = type_scale::row(if compact { 84 } else { 112 }, 32);
        let pad_v = if compact { 14 } else { 20 };
        thumb_h + 2 * pad_v
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_mystery_header(
        &mut self,
        c: &mut Canvas,
        (x, y, w, card_h): (i32, i32, i32, i32),
        system: &str,
        system_name: &str,
        name: &str,
        path: &PathBuf,
        accent: u32,
        sub_note: &str,
        compact: bool,
    ) {
        let p = pal();
        let stripe_w = 8;
        let pad_v = if compact { 14 } else { 20 };
        let thumb_h = (card_h - 2 * pad_v).max(60);
        let thumb_w = thumb_h * 4 / 5;
        let pad_h = if compact { 18 } else { 24 };

        if pocket_ui::retro::on() {
            pocket_ui::retro::notched(c, x, y, w, card_h, p.spine);
        } else {
            c.rect(x, y, w, card_h, p.spine);
        }
        c.rect(x, y, stripe_w, card_h, accent);

        // Cover thumbnail on the left (crisp bounded aspect fit) or a clean console badge when no cover exists.
        let tx = x + stripe_w + pad_h;
        let ty = y + pad_v;
        let cover_file = {
            let p = pocket_ui::covers::active_cover_path(&self.data_dir, system, path);
            if p.exists() { Some(p) } else { self.gamelist_cover(system, path) }
        };
        if let Some(img) = cover_file.and_then(|cp| self.picture(&cp, thumb_w, thumb_h)) {
            let (iw, ih) = (img.w as i32, img.h as i32);
            if iw > 0 && ih > 0 {
                let ox = tx + (thumb_w - iw) / 2;
                let oy = ty + (thumb_h - ih) / 2;
                c.blit_scaled(&img, ox, oy, iw, ih);
            }
        } else {
            let badge_bg = mix(accent, p.void, 160);
            c.rect(tx, ty, thumb_w, thumb_h, badge_bg);
            c.rect(tx, ty, thumb_w, 6, accent);
            let short = super::system_short(&self.systems, system);
            let (bpx, label) = self.text.fit_sizes(Face::Title, &[28, 24, 20], &short, thumb_w - 10);
            let bw = self.text.literal(|t| t.width(Face::Title, bpx, &label));
            let base = ty + thumb_h / 2 + type_scale::mid(bpx);
            self.text.draw_name(c, Face::Title, bpx, tx + (thumb_w - bw) / 2, base, p.chalk, &label);
        }

        // Right of thumbnail: Eyebrow "Mystery Box", literal Game title, and translated console + status line.
        let text_x = tx + thumb_w + pad_h;
        let text_w = (x + w - pad_h - text_x).max(120);

        let eye_px = if compact { 22 } else { 26 };
        let eye = self.text.fit(Face::Title, eye_px, "Mystery Box", text_w);
        let title_sizes: &[u32] = if compact { &[34, 30, 26, 22] } else { &[44, 38, 32, 28, 24] };
        let (tpx, title) = self.text.literal(|t| t.fit_sizes(Face::Title, title_sizes, name, text_w));
        let meta_px = if compact { 20 } else { 24 };
        let meta = format!("{system_name} · {}", pocket_ui::i18n::tr(sub_note));
        let meta_shown = self.text.literal(|t| t.fit(Face::Body, meta_px, &meta, text_w));

        let g1 = if compact { 8 } else { 10 };
        let g2 = if compact { 6 } else { 8 };
        let ep = type_scale::px(eye_px) as i32;
        let tp = type_scale::px(tpx) as i32;
        let mp = type_scale::px(meta_px) as i32;
        let block = ep + g1 + tp + g2 + mp;
        let start_y = y + ((card_h - block) / 2).max(pad_v / 2);

        let eye_base = start_y + ep * 4 / 5;
        let title_base = start_y + ep + g1 + tp * 4 / 5;
        let meta_base = start_y + ep + g1 + tp + g2 + mp * 4 / 5;

        self.text.draw(c, Face::Title, eye_px, text_x, eye_base, p.amber, &eye);
        self.text.draw_name(c, Face::Title, tpx, text_x, title_base, p.chalk, &title);
        self.text.draw_name(c, Face::Body, meta_px, text_x, meta_base, p.dust, &meta_shown);
    }

    fn measure_mystery_row(&mut self, w: i32, max_h: i32, label: &str, sub: &str, compact: bool) -> i32 {
        let inner_w = (w - 2 * NU_BTN_PAD - 16).max(120);
        let title_sizes: &[u32] = if compact { &[30, 26, 22] } else { &[36, 32, 28] };
        let (tpx, _) = self.text.fit_sizes(Face::Title, title_sizes, label, inner_w);
        let sub_px = if compact { 20 } else { 24 };
        let lines = self.text.wrap_prose(Face::Body, sub_px, sub, inner_w);
        let sub_lines = lines.len().clamp(1, 2) as i32;
        let tp = type_scale::px(tpx) as i32;
        let sub_h = sub_lines * type_scale::line(sub_px, 4);
        let ideal = tp + sub_h + if compact { 26 } else { 36 };
        ideal.min(max_h).max(52)
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_mystery_action_row(
        &mut self,
        c: &mut Canvas,
        (x, y, w, h): (i32, i32, i32, i32),
        accent: u32,
        label: &str,
        sub: &str,
        selected: bool,
        compact: bool,
    ) {
        let p = pal();
        let stripe_w = 8;
        // Keep clean padding matching `kit::selection` (no protruding square stripe over Barlow rounded pill
        // or Retro selection arrow!).
        let inner_x = x + NU_BTN_PAD + 10;
        let inner_w = (w - 2 * NU_BTN_PAD - 20).max(120);
        let title_sizes: &[u32] = if compact { &[30, 26, 22] } else { &[36, 32, 28] };
        let (tpx, title) = self.text.fit_sizes(Face::Title, title_sizes, label, inner_w);
        let sub_px = if compact { 20 } else { 24 };
        let mut sub_lines = self.text.wrap_prose(Face::Body, sub_px, sub, inner_w);
        if sub_lines.len() > 2 {
            let rest = sub_lines[1..].join(" ");
            sub_lines.truncate(1);
            sub_lines.push(self.text.fit(Face::Body, sub_px, &rest, inner_w));
        }

        if selected {
            pocket_ui::kit::selection(c, x, y, w, h);
        } else {
            if pocket_ui::retro::on() {
                pocket_ui::retro::notched(c, x, y, w, h, p.spine);
            } else {
                c.rect(x, y, w, h, p.spine);
            }
            c.rect(x, y, stripe_w, h, mix(accent, p.spine, 160));
        }

        let (fg, dim) = if selected { (p.ink, p.label_dust) } else { (p.chalk, p.dust) };
        let tp = type_scale::px(tpx) as i32;
        let step = type_scale::line(sub_px, 4);
        let max_lines = if h >= tp + 2 * step + 18 {
            sub_lines.len().min(2)
        } else if h >= tp + step + 14 {
            sub_lines.len().min(1)
        } else {
            0
        };

        if max_lines > 0 {
            let gap = if compact { 6 } else { 8 };
            let block = tp + gap + max_lines as i32 * step - 4;
            let top_pad = ((h - block) / 2).max(6);
            let title_base = y + top_pad + tp * 4 / 5;
            self.text.draw(c, Face::Title, tpx, inner_x, title_base, fg, &title);
            let mut sb = y + top_pad + tp + gap + type_scale::px(sub_px) as i32 * 4 / 5;
            for (idx, line) in sub_lines.iter().take(max_lines).enumerate() {
                let shown = if idx + 1 == max_lines && sub_lines.len() > max_lines {
                    self.text.fit(Face::Body, sub_px, sub, inner_w)
                } else {
                    line.clone()
                };
                self.text.draw(c, Face::Body, sub_px, inner_x, sb, dim, &shown);
                sb += step;
            }
        } else {
            let title_base = y + h / 2 + type_scale::mid(tpx);
            self.text.draw(c, Face::Title, tpx, inner_x, title_base, fg, &title);
        }
    }

    /// `--snapshot mystery-box:tries` (only with POCKETUI_MOCK, on a made-up library): a console's first game drawn from the
    /// box and its start cancelled, the same game started from the shelf and played 400 s, then drawn again and played 400 s,
    /// each through the app's own start and end. Prints after each whether a try is on, whether the exit sheet is up and
    /// whether the game stands on the shelf.
    fn mystery_box_tries(&mut self) {
        if !pocket_ui::proc::mock() {
            return;
        }
        self.shelf_snapshot("snes:shelf");
        let Some(sys) = self.systems.iter().find(|s| s.name == "snes") else { return };
        let (system, system_name) = (sys.name.clone(), sys.fullname.clone());
        let Some((name, path)) = sys.games.first().map(|g| (g.name.clone(), g.path.clone())) else { return };
        for step in ["cancelled", "from the shelf", "played"] {
            if step == "from the shelf" {
                self.launch(system.clone(), name.clone(), path.clone());
            } else {
                self.mystery_overlay =
                    Some(Overlay::Reveal { system: system.clone(), system_name: system_name.clone(), name: name.clone(), path: path.clone(), stripe: 0, seen: Vec::new() });
                self.mystery_box_input(CONFIRM);
            }
            if let Some(p) = self.pending_launch.as_mut().filter(|_| step == "cancelled") {
                p.cancelled = Some("Start cancelled".into());
            }
            let asked = Instant::now();
            while self.pending_launch.is_some() && asked.elapsed().as_secs() < 10 {
                self.launch_response_painted();
                self.launch_poll();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            self.mystery_box_tick(Instant::now());
            let (started, on) = (self.running.is_some(), self.mystery_session.is_some());
            if started {
                self.game_exited(400, true, Default::default(), false);
            }
            println!("mystery try {step}: started={started} on={on} sheet={} shelved={}", self.mystery_overlay.is_some(), self.shelf_space.shelf.contains(&path));
            self.mystery_overlay = None;
        }
    }

    /// `--snapshot mystery-box:reveal` or `--snapshot mystery-box:exit[:<sel>]`: deterministic snapshot for visual QA.
    pub(crate) fn mystery_box_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("mystery-box") else { return false };
        let parts: Vec<&str> = rest.split(':').filter(|s| !s.is_empty()).collect();
        let mode = parts.first().copied().unwrap_or("exit");
        if mode == "tries" {
            self.mystery_box_tries();
            return true;
        }
        let sel = parts.get(1).and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
        // Pick a real game from the snapshot library (preferring SNES/GBA with cover art).
        let picked = self
            .systems
            .iter()
            .find_map(|s| s.games.first().map(|g| (s.name.clone(), s.fullname.clone(), g.name.clone(), g.path.clone(), stripe(&s.name))))
            .unwrap_or_else(|| {
                (
                    "gba".into(),
                    "Game Boy Advance".into(),
                    "Golden Sun".into(),
                    PathBuf::from("/storage/roms/gba/Golden Sun.gba"),
                    stripe("gba"),
                )
            });
        let (system, system_name, name, path, accent) = picked;
        self.mystery_overlay = Some(match mode {
            "reveal" => Overlay::Reveal {
                system,
                system_name,
                name,
                path,
                stripe: accent,
                seen: Vec::new(),
            },
            _ => Overlay::Exit {
                system,
                system_name,
                name,
                path,
                stripe: accent,
                secs: 300,
                sel: sel.min(ExitChoice::ALL.len() - 1),
                seen: Vec::new(),
                was_in_recents: false,
            },
        });
        true
    }
}
