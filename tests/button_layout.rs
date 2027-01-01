//! Settings → Controls → Buttons → Button layout, from a physical button to what a screen does (docs/DEVELOPING.md): a pad's
//! button goes through `Remap`, then `PadState::merge` as in `user_event`, then the screen's own `press`/`input`.
//! The screens here are the ones that take roles the way all of them do (`Button::East` confirms).

use pocket_ui::button_layout::{ButtonLayout, Remap};
use pocket_ui::keyboard::{Keyboard, Outcome};
use pocket_ui::pad::{Button, PadEvent, PadState};
use pocket_ui::switcher::{Action, Entry, Switcher};
use pocket_ui::touch::hint_button;

#[cfg(target_os = "linux")]
include!("common/root.rs");

/// What the menus get when `button` is pressed (and let go) on a pad, in `layout`.
fn through(layout: ButtonLayout, remap: &mut Remap, pad: &mut PadState, button: Button) -> Button {
    let mut seen = Vec::new();
    for pressed in [true, false] {
        for e in pad.merge(remap.event_with(layout, PadEvent::Button { source: 0, button, pressed })) {
            if let PadEvent::Button { button, pressed: true, .. } = e {
                seen.push(button);
            }
        }
    }
    assert_eq!(seen.len(), 1, "one press reaches the screens: {seen:?}");
    seen[0]
}

fn switcher() -> Switcher {
    let entry = |name: &str| Entry::new("snes", name, std::path::Path::new(&format!("/nonexistent/{name}.sfc")), name.into(), String::new(), 0, false, None);
    Switcher::new(vec![entry("one"), entry("two")], false)
}

/// The four face buttons by where they sit: right, bottom, top, left.
const RIGHT: Button = Button::East;
const BOTTOM: Button = Button::South;
const TOP: Button = Button::North;
const LEFT: Button = Button::West;

#[test]
fn nintendo_is_what_the_pocket_always_did() {
    let (mut remap, mut pad) = (Remap::default(), PadState::new(vec![]));
    for b in Button::ALL {
        assert_eq!(through(ButtonLayout::Nintendo, &mut remap, &mut pad, b), b, "{b:?}");
    }
    let mut kb = Keyboard::default();
    assert_eq!(kb.press(through(ButtonLayout::Nintendo, &mut remap, &mut pad, RIGHT)), Outcome::Editing);
    assert_eq!(kb.text.len(), 1, "the right button types the key");
    assert_eq!(kb.press(through(ButtonLayout::Nintendo, &mut remap, &mut pad, BOTTOM)), Outcome::Editing);
    assert!(kb.text.is_empty(), "the bottom button deletes");
}

#[test]
fn xbox_confirms_at_the_bottom_in_the_keyboard() {
    let (mut remap, mut pad) = (Remap::default(), PadState::new(vec![]));
    let mut kb = Keyboard::default();
    let x = ButtonLayout::Xbox;
    kb.press(through(x, &mut remap, &mut pad, BOTTOM));
    assert_eq!(kb.text.len(), 1, "A (bottom) types the key");
    // The right button is B: it deletes, and on an empty text it cancels.
    kb.press(through(x, &mut remap, &mut pad, RIGHT));
    assert!(kb.text.is_empty());
    assert_eq!(kb.press(through(x, &mut remap, &mut pad, RIGHT)), Outcome::Cancelled);
    // X is on the left (Shift), Y on top (symbols).
    kb.press(through(x, &mut remap, &mut pad, LEFT));
    assert!(kb.shift, "X (left) is Shift");
    kb.press(through(x, &mut remap, &mut pad, TOP));
    assert!(kb.symbols, "Y (top) is the symbols");
}

#[test]
fn xbox_plays_with_the_bottom_button_in_the_switcher() {
    let (mut remap, mut pad) = (Remap::default(), PadState::new(vec![]));
    let x = ButtonLayout::Xbox;
    let mut s = switcher();
    assert_eq!(s.input(through(x, &mut remap, &mut pad, BOTTOM)), Action::Play(0), "A plays");
    assert_eq!(s.input(through(x, &mut remap, &mut pad, RIGHT)), Action::Close, "B closes");
    assert_eq!(s.input(through(x, &mut remap, &mut pad, TOP)), Action::Favorite(0), "Y (top) stars");
    assert_eq!(s.input(through(x, &mut remap, &mut pad, LEFT)), Action::None, "X (left) does nothing");
    // The same buttons in the start layout do the opposite.
    let n = ButtonLayout::Nintendo;
    assert_eq!(s.input(through(n, &mut remap, &mut pad, RIGHT)), Action::Play(0));
    assert_eq!(s.input(through(n, &mut remap, &mut pad, BOTTOM)), Action::Close);
}

#[test]
fn the_hints_say_the_layouts_letters_and_the_pills_press_those_roles() {
    // The hint bar is drawn from roles ("A", "B"), the same in both layouts; a tap on a pill sends the role itself,
    // past `Remap`, so it does what its letter says in either layout.
    let s = switcher();
    let hints = s.hints();
    for (key, role) in [("A", Button::East), ("B", Button::South), ("X", Button::North), ("Y", Button::West)] {
        assert_eq!(hint_button(key), Some(role));
    }
    assert!(hints.iter().any(|h| h.0 == "A") && hints.iter().any(|h| h.0 == "B"));
    // The physical buttons that play those roles are the ones the settings page and the manual describe.
    assert_eq!(ButtonLayout::Xbox.role(BOTTOM), hint_button("A").unwrap());
    assert_eq!(ButtonLayout::Nintendo.role(RIGHT), hint_button("A").unwrap());
}

#[test]
fn switching_the_layout_with_a_press_leaves_nothing_held() {
    // Settings: the bottom button (A in Xbox) switches back to Nintendo; the release arrives in Nintendo.
    let (mut remap, mut pad) = (Remap::default(), PadState::new(vec![]));
    let down = pad.merge(remap.event_with(ButtonLayout::Xbox, PadEvent::Button { source: 0, button: BOTTOM, pressed: true }));
    assert_eq!(down.len(), 1);
    let up = pad.merge(remap.event_with(ButtonLayout::Nintendo, PadEvent::Button { source: 0, button: BOTTOM, pressed: false }));
    assert_eq!(up.len(), 1, "the release reaches the pad state");
    for b in Button::ALL {
        assert!(!pad.is_pressed(b), "{b:?} is let go");
    }
}

#[test]
fn only_the_face_buttons_move() {
    let (mut remap, mut pad) = (Remap::default(), PadState::new(vec![]));
    for b in Button::ALL {
        let want = match b {
            Button::South => Button::East,
            Button::East => Button::South,
            Button::North => Button::West,
            Button::West => Button::North,
            other => other,
        };
        assert_eq!(through(ButtonLayout::Xbox, &mut remap, &mut pad, b), want, "{b:?}");
    }
}

/// Captured descriptors through the same decoder, controller merge, menu roles and
/// hosted-game input used on a handheld. No uinput device or physical pad needed.
#[cfg(target_os = "linux")]
mod input_corpus_tests {
    use evdev::InputEvent;
    use pocket_ui::button_layout::{ButtonLayout, Remap};
    use pocket_ui::hotkeys::{Action, Enabled, Hotkeys};
    use pocket_ui::pad::{decode::Decoder, Button, Controller, PadEvent, PadState};
    use pocket_ui::players::Inputs;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Fixture { provenance: String, nodes: Vec<Node> }
    #[derive(Deserialize)]
    struct Id { bustype: u16, vendor: u16, product: u16, version: u16 }
    #[derive(Deserialize)]
    struct Node { name: String, id: Id, keys: Vec<u16>, abs: Vec<[i32; 6]>, bitmaps: std::collections::BTreeMap<String, String>, expected_keys: Vec<Key>, #[serde(default)] expected_axes: Vec<AxisCase> }
    #[derive(Deserialize)]
    struct Key { code: u16, physical: Option<Button>, menu_nintendo: Option<Button>, menu_xbox: Option<Button>, retro_mask: u16 }
    #[derive(Deserialize)]
    struct AxisCase { code: u16, axis: Option<AxisName>, hat: Option<String> }
    #[derive(Clone,Copy,Deserialize)]
    #[serde(rename_all="SCREAMING_SNAKE_CASE")]
    enum AxisName { LeftX, LeftY, RightX, RightY, L2, R2 }
    impl AxisName {
        fn value(self, p: &PadState) -> f32 { match self { Self::LeftX=>p.left.0, Self::LeftY=>p.left.1, Self::RightX=>p.right.0, Self::RightY=>p.right.1, Self::L2=>p.l2, Self::R2=>p.r2 } }
        fn trigger(self) -> Option<Button> { match self {Self::L2=>Some(Button::L2),Self::R2=>Some(Button::R2),_=>None} }
    }
    struct Path { decoder: Decoder, menu: PadState, roles: Remap, input: Inputs, hotkeys: Hotkeys, layout: ButtonLayout }
    impl Path {
        fn new(node: &Node, layout: ButtonLayout, legacy_fkeys: bool, model: Option<pocket_ui::device::Model>) -> Self {
            let decoder=Decoder::with_caps_for_device((node.id.bustype,node.id.vendor,node.id.product,node.id.version),&node.name,node.keys.clone(),node.abs.iter().map(|a|(a[0] as u16,a[1],a[2])).collect(),legacy_fkeys,model);
            let mut menu=PadState::new(vec![]);
            let input=Inputs::new(vec![],None);
            let connected=PadEvent::Connected { source:0,controller:Controller::builtin() };
            menu.merge(connected.clone()); input.feed(connected, |_|{}); input.arrange();
            let mut hotkeys=Hotkeys::new(Enabled::default());
            #[cfg(feature="brick")]
            {
                // The same settings load as pocket-core, rather than hard-coded actions.
                let dir=tempfile::tempdir().unwrap();
                std::fs::write(dir.path().join("brick-keys.json"),r#"{"f1":"save","f2":"load"}"#).unwrap();
                let keys=pocket_ui::brick_hw::FKeys::load(dir.path());
                hotkeys.set_f_keys([pocket_ui::hotkeys::action_of(keys.f1),pocket_ui::hotkeys::action_of(keys.f2)]);
            }
            // Keep this mutable in both feature builds; it is fed below.
            let _ = &mut hotkeys;
            Self { decoder,menu,roles:Remap::default(),input,hotkeys,layout }
        }
        fn feed(&mut self, kind:u16, code:u16, value:i32) -> Vec<PadEvent> {
            let events=self.decoder.event(0,InputEvent::new(kind,code,value));
            for e in &events {
                self.input.feed(e.clone(),|merged| self.hotkeys.feed(merged));
                let role=self.roles.event_with(self.layout,e.clone());
                self.menu.merge(role);
            }
            events
        }
    }
    fn bits(node: &Node, field: &str) -> Vec<u16> {
        if let Some(bytes) = node.bitmaps.get(&format!("{field}_bytes_le")) {
            (0..bytes.len()/2).flat_map(|i| {
                let byte=u8::from_str_radix(&bytes[i*2..i*2+2],16).unwrap();
                (0..8).filter(move |b| byte & (1<<b) != 0).map(move |b| (i*8+b) as u16)
            }).collect()
        } else if let Some(hex) = node.bitmaps.get(&format!("{field}_hex")) {
            hex.chars().rev().enumerate().flat_map(|(i,c)| {
                let nibble=c.to_digit(16).unwrap();
                (0..4).filter(move |b| nibble & (1<<b) != 0).map(move |b| (i*4+b) as u16)
            }).collect()
        } else {
            node.bitmaps[field].split_whitespace().rev().enumerate().flat_map(|(i,word)| {
                let word=u64::from_str_radix(word,16).unwrap();
                (0..64).filter(move |b| word & (1<<b) != 0).map(move |b| (i*64+b) as u16)
            }).collect()
        }
    }
    fn check(file:&str) {
        check_for_model(file, None);
    }
    fn check_for_model(file:&str, device_key: Option<&str>) {
        let model = device_key.and_then(|k| pocket_ui::device::from_override(k).model);
        let bytes=std::fs::read(std::path::Path::new(&crate::ROOT).join("tests/fixtures/input").join(file)).unwrap();
        let fixture:Fixture=serde_json::from_slice(&bytes).unwrap();
        assert!(!fixture.provenance.is_empty());
        for node in fixture.nodes {
            assert_eq!(bits(&node,"key"),node.keys,"{} key list differs from captured bitmap",node.name);
            assert_eq!(bits(&node,"abs"),node.abs.iter().map(|a|a[0] as u16).collect::<Vec<_>>(),"{} axis list differs from captured bitmap",node.name);
            // Every advertised key and axis must be accounted for, including explicitly unused ones.
            assert_eq!(node.keys,node.expected_keys.iter().map(|k|k.code).collect::<Vec<_>>(),"{} keys missing from the evidence",node.name);
            assert_eq!(node.abs.iter().map(|a|a[0] as u16).collect::<Vec<_>>(),node.expected_axes.iter().map(|a|a.code).collect::<Vec<_>>(),"{} axes missing",node.name);
            for layout in [ButtonLayout::Nintendo,ButtonLayout::Xbox] {
                let mut path=Path::new(&node,layout,file == "trimui-brick.json",model);
                for k in &node.expected_keys {
                    for down in [true,false] {
                        path.feed(1,k.code,i32::from(down));
                        let role=if layout==ButtonLayout::Nintendo {k.menu_nintendo} else {k.menu_xbox};
                        for b in Button::ALL { assert_eq!(path.menu.is_pressed(b),down && role==Some(b),"{} key {} menu {layout:?} {b:?}",node.name,k.code); }
                        assert_eq!(path.input.buttons(0),if down {k.retro_mask} else {0},"{} key {} must keep its game button in both menu layouts",node.name,k.code);
                        let actions=path.hotkeys.take();
                        let expected=match (down,k.physical) {
                            #[cfg(feature="brick")]
                            (true,Some(Button::F1))=>vec![Action::Save],
                            #[cfg(feature="brick")]
                            (true,Some(Button::F2))=>vec![Action::Load],
                            _=>vec![],
                        };
                        assert_eq!(actions,expected,"{} key {} shortcut",node.name,k.code);
                    }
                }
                for case in &node.expected_axes {
                    let a=node.abs.iter().find(|a|a[0]==i32::from(case.code)).unwrap();
                    if let Some(axis)=case.axis {
                        for (value,want) in [(a[1],if axis.trigger().is_some(){0.0}else{-1.0}),(a[2],1.0),(a[1],if axis.trigger().is_some(){0.0}else{-1.0})] {
                            path.feed(3,case.code,value);
                            assert!((axis.value(&path.menu)-want).abs()<0.01,"{} axis {} menu: {} != {want}",node.name,case.code,axis.value(&path.menu));
                            if let Some(b)=axis.trigger() {
                                assert_eq!(path.menu.is_pressed(b),want>0.5,"{} axis {} trigger",node.name,case.code);
                                let mask=if b==Button::L2 {1<<12}else{1<<13};
                                assert_eq!(path.input.buttons(0)&mask!=0,want>0.5,"{} axis {} game trigger",node.name,case.code);
                            } else {
                                let index=match axis {AxisName::LeftX=>0,AxisName::LeftY=>1,AxisName::RightX=>2,AxisName::RightY=>3,_=>unreachable!()};
                                let actual=path.input.sticks(0).analog(true)[index];
                                assert_eq!(actual.signum(),if want>0.0 {1}else{-1},"{} axis {} game stick",node.name,case.code);
                            }
                        }
                        path.feed(3,case.code,if axis.trigger().is_some(){a[1]}else{(a[1]+a[2])/2});
                    } else if let Some(hat)=&case.hat {
                        let buttons=if hat=="HORIZONTAL" {[Button::Left,Button::Right]}else{[Button::Up,Button::Down]};
                        for (value,b) in [(-1,buttons[0]),(1,buttons[1])] {
                            path.feed(3,case.code,value);
                            assert!(path.menu.is_pressed(b),"{} D-pad {b:?}",node.name);
                            assert_ne!(path.input.buttons(0),0,"{} game D-pad {b:?}",node.name);
                            path.feed(3,case.code,0);
                            assert!(!path.menu.is_pressed(b)); assert_eq!(path.input.buttons(0),0);
                        }
                    } else {
                        assert!(path.feed(3,case.code,a[2]).is_empty(),"{} unused axis {} must not press a trigger",node.name,case.code);
                    }
                }
                // A trigger reported as both a key and an axis must survive either
                // release order and produce only one held game/menu button.
                for case in &node.expected_axes {
                    let Some(button) = case.axis.and_then(AxisName::trigger) else { continue };
                    let Some(key) = node.expected_keys.iter().find(|k| k.physical == Some(button)) else { continue };
                    let range = node.abs.iter().find(|a| a[0] == i32::from(case.code)).unwrap();
                    let mask = if button == Button::L2 { 1 << 12 } else { 1 << 13 };
                    for key_first in [true, false] {
                        path.feed(1, key.code, 1);
                        path.feed(3, case.code, range[2]);
                        assert!(path.menu.is_pressed(button));
                        assert_ne!(path.input.buttons(0) & mask, 0);
                        if key_first { path.feed(1, key.code, 0); }
                        else { path.feed(3, case.code, range[1]); }
                        assert!(path.menu.is_pressed(button), "{} trigger survives first release", node.name);
                        assert_ne!(path.input.buttons(0) & mask, 0);
                        if key_first { path.feed(3, case.code, range[1]); }
                        else { path.feed(1, key.code, 0); }
                        assert!(!path.menu.is_pressed(button));
                        assert_eq!(path.input.buttons(0) & mask, 0);
                    }
                }
                // MENU + shoulder shortcuts must still work after every physical input has been released.
                // Keyboard-only companion nodes have no shoulders and are covered by their menu-role assertions.
                if let Some(save) = node.expected_keys.iter().find(|k| k.physical == Some(Button::R1)) {
                    for home in node.expected_keys.iter().filter(|k| k.physical == Some(Button::Mode)) {
                        path.feed(1, home.code, 1);
                        path.feed(1, save.code, 1);
                        path.feed(1, save.code, 0);
                        path.feed(1, home.code, 0);
                        assert_eq!(path.hotkeys.take(), vec![Action::Save], "{} MENU({}) + R1", node.name, home.code);
                    }
                }
            }
        }
    }
    fn timed_event(ms: u64, kind: u16, code: u16, value: i32) -> InputEvent {
        let d = std::time::Duration::from_millis(1_000_000 + ms);
        InputEvent::from(libc::input_event {
            time: libc::timeval { tv_sec: d.as_secs() as _, tv_usec: d.subsec_micros() as _ },
            type_: kind,
            code,
            value,
        })
    }
    #[derive(Deserialize)]
    struct AndroidFixture { provenance: String, device: String, expected_keys: Vec<AndroidKey> }
    #[derive(Deserialize)]
    struct AndroidKey { keycode: i32, name: String, physical: Option<Button>, menu_nintendo: Option<Button>, menu_xbox: Option<Button>, retro_mask: u16 }

    #[test] fn rg35xx_plus(){check("rg35xx-plus.json")}
    #[test] fn retroid_mini_native(){check("retroid-mini-native.json")}
    #[test] fn odin_native(){check("odin-native.json")}
    #[test] fn retroid_mini_inputplumber(){check("retroid-mini-inputplumber.json")}
    #[test] fn odin_inputplumber(){check("odin-inputplumber.json")}
    #[test] fn lite2_d(){check("8bitdo-lite2-d.json")}
    #[test] fn lite2_s(){check("8bitdo-lite2-s.json")}
    #[test] fn r36s_rk3326(){check_for_model("r36s-rk3326.json", Some("r36s"))}
    #[test]
    #[cfg(feature="brick")]
    fn r36s_darkos(){check_for_model("r36s-darkos.json", Some("darkos-r36s"))}
    #[test]
    fn rk3566_rgb30() {
        check_for_model("rk3566-rgb30.json", Some("rgb30"));
        // InputPlumber on RK3566 echoes BTN_MODE (316) right behind BTN_SELECT (314): the echo filter must drop it
        // while keeping right-stick click (318) as HOME.
        let bytes = std::fs::read(std::path::Path::new(&crate::ROOT).join("tests/fixtures/input/rk3566-rgb30.json")).unwrap();
        let fixture: Fixture = serde_json::from_slice(&bytes).unwrap();
        let pad = fixture.nodes.iter().find(|n| n.name.contains("DualSense")).unwrap();
        let model = pocket_ui::device::from_override("rgb30").model;
        let mut dec = Decoder::with_caps_for_device(
            (pad.id.bustype, pad.id.vendor, pad.id.product, pad.id.version),
            &pad.name,
            pad.keys.clone(),
            pad.abs.iter().map(|a| (a[0] as u16, a[1], a[2])).collect(),
            false,
            model,
        );
        assert!(dec.guide_echo(), "RGB30 InputPlumber pad must enable guide_echo");
        let got: Vec<_> = [
            timed_event(0, 1, 314, 1),
            timed_event(5, 1, 316, 1),
            timed_event(50, 1, 316, 0),
            timed_event(55, 1, 314, 0),
        ]
        .into_iter()
        .flat_map(|e| dec.event(0, e))
        .filter_map(|e| match e { PadEvent::Button { button, pressed, .. } => Some((button, pressed)), _ => None })
        .collect();
        assert_eq!(got, [(Button::Select, true), (Button::Select, false)], "echoed BTN_MODE after SELECT is dropped");
        let r3: Vec<_> = [timed_event(200, 1, 318, 1), timed_event(250, 1, 318, 0)]
            .into_iter()
            .flat_map(|e| dec.event(0, e))
            .filter_map(|e| match e { PadEvent::Button { button, pressed, .. } => Some((button, pressed)), _ => None })
            .collect();
        assert_eq!(r3, [(Button::Mode, true), (Button::Mode, false)], "RGB30 right-stick click maps to HOME");
    }
    #[test] fn rg_cubexx(){check_for_model("rg-cubexx.json", Some("rgcubexx"))}
    #[test]
    fn rg_rotate() {
        check_for_model("rg-rotate.json", Some("rgrotate"));
        // RG Rotate's d-pad rebound filter must swallow a 10 ms opposite-contact bounce on ABS_HAT0X.
        let bytes = std::fs::read(std::path::Path::new(&crate::ROOT).join("tests/fixtures/input/rg-rotate.json")).unwrap();
        let fixture: Fixture = serde_json::from_slice(&bytes).unwrap();
        let pad = fixture.nodes.iter().find(|n| n.name.contains("DualSense")).unwrap();
        let model = pocket_ui::device::from_override("rgrotate").model;
        let mut dec = Decoder::with_caps_for_device(
            (pad.id.bustype, pad.id.vendor, pad.id.product, pad.id.version),
            &pad.name,
            pad.keys.clone(),
            pad.abs.iter().map(|a| (a[0] as u16, a[1], a[2])).collect(),
            false,
            model,
        );
        let got: Vec<_> = [timed_event(0, 3, 16, -1), timed_event(10, 3, 16, 1), timed_event(60, 3, 16, 0)]
            .into_iter()
            .flat_map(|e| dec.event(0, e))
            .filter_map(|e| match e { PadEvent::Button { button, pressed, .. } => Some((button, pressed)), _ => None })
            .collect();
        assert_eq!(got, [(Button::Left, true), (Button::Left, false)], "10 ms opposite contact rebound dropped");
    }
    #[test]
    fn android_pad() {
        let bytes = std::fs::read(std::path::Path::new(&crate::ROOT).join("tests/fixtures/input/android-pad.json")).unwrap();
        let fixture: AndroidFixture = serde_json::from_slice(&bytes).unwrap();
        assert!(!fixture.provenance.is_empty() && !fixture.device.is_empty());
        let decode = |code: i32| match code {
            110 => Some(Button::Mode),
            24 => Some(Button::VolUp),
            25 => Some(Button::VolDown),
            other => pocket_ui::pad::android::button(other),
        };
        for layout in [ButtonLayout::Nintendo, ButtonLayout::Xbox] {
            let mut menu = PadState::new(vec![]);
            let mut roles = Remap::default();
            let input = Inputs::new(vec![], None);
            let mut hotkeys = Hotkeys::new(Enabled::default());
            let connected = PadEvent::Connected { source: 0, controller: Controller::builtin() };
            menu.merge(connected.clone());
            input.feed(connected, |_| {});
            input.arrange();
            for k in &fixture.expected_keys {
                let physical = decode(k.keycode);
                assert_eq!(physical, k.physical, "Android key {} ({}) physical button", k.keycode, k.name);
                let Some(button) = physical else { continue };
                for down in [true, false] {
                    let ev = PadEvent::Button { source: 0, button, pressed: down };
                    input.feed(ev.clone(), |merged| hotkeys.feed(merged));
                    menu.merge(roles.event_with(layout, ev));
                    let role = if layout == ButtonLayout::Nintendo { k.menu_nintendo } else { k.menu_xbox };
                    for b in Button::ALL {
                        assert_eq!(menu.is_pressed(b), down && role == Some(b), "Android {} ({}) menu {layout:?} {b:?}", k.keycode, k.name);
                    }
                    assert_eq!(input.buttons(0), if down { k.retro_mask } else { 0 }, "Android {} ({}) retro mask", k.keycode, k.name);
                }
            }
            // MODE (110) + R1 (103) quick-save shortcut.
            for (code, down) in [(110, true), (103, true), (103, false), (110, false)] {
                let button = decode(code).unwrap();
                input.feed(PadEvent::Button { source: 0, button, pressed: down }, |merged| hotkeys.feed(merged));
            }
            assert_eq!(hotkeys.take(), vec![Action::Save], "Android MODE + R1");
        }
    }
    #[test]
    #[cfg(feature="brick")]
    fn trimui_brick(){check("trimui-brick.json")}
    #[test]
    #[cfg(feature="brick")]
    fn trimui_smart_pro(){check_for_model("trimui-smart-pro.json", Some("smartpro"))}
}

/// The FN slider's choice from the Settings page's own writer to the watcher `start.sh` starts on the card.
#[cfg(all(target_os = "linux", feature = "brick"))]
mod brick_hw {
    mod tests {
        #[test]
        fn the_saved_slider_choice_reaches_the_card_watcher() {
            let d = tempfile::tempdir().unwrap();
            pocket_ui::brick_hw::Slider::Nothing.save(d.path());
            let choice = d.path().join("brick-slider");
            // Without this file the script writes the choice itself and the page's writer goes unchecked.
            assert!(choice.is_file(), "the Settings page wrote no choice");
            let out = std::process::Command::new("bash")
                .arg(std::path::Path::new(&crate::ROOT).join("scripts/test-brick-card.sh"))
                .env("BRICK_SLIDER_TESTS_ONLY", "1")
                .env("BRICK_SLIDER_TEST_CHOICE", &choice)
                .output().expect("host card launcher probe");
            assert!(out.status.success(), "{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        }
    }
}
