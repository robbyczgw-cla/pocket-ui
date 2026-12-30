#!/usr/bin/env python3
"""Generates src/game_profiles_data.rs from assets/data/game-profiles/*.toml.

    scripts/game-profiles-gen.py           rewrite src/game_profiles_data.rs
    scripts/game-profiles-gen.py --check   exit 1 if src/game_profiles_data.rs differs or schema validation fails

Standard library only (tomllib, Python 3.11 or newer). All file I/O uses explicit UTF-8 so the script behaves
identically under LC_ALL=C and PYTHONUTF8=0.
"""
import functools
import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PROFILES_DIR = ROOT / "assets/data/game-profiles"
RUST = ROOT / "src/game_profiles_data.rs"

TIERS = {
    "low": "DeviceTier::Low",
    "mid": "DeviceTier::Mid",
    "high": "DeviceTier::High",
    "ultra": "DeviceTier::Ultra",
}
TIER_ORDER = ("low", "mid", "high", "ultra")
CAPABILITIES = {"vulkan_parallel_rdp"}

TOP_KEYS = {"meta", "tier_default", "profile"}
META_KEYS = {"system", "schema"}
TIER_DEFAULT_KEYS = {"core", "tiers", "requires", "options"}
PROFILE_KEYS = {"id", "title", "crcs", "serials", "codes", "internal_names", "titles", "ini_files", "summary", "why", "source", "rule"}
RULE_KEYS = {"core", "tiers", "requires", "options"}

# Verified per-core allowlist of option keys and exact valid libretro option values.
# Keeps invalid keys or wrong casing (such as "enabled" instead of "True") out of the tree at build time.
CORE_OPTION_SCHEMA = {
    "mupen64plus_next": {
        "mupen64plus-rdp-plugin": {"angrylion", "parallel", "gliden64"},
        "mupen64plus-rsp-plugin": {"cxd4", "parallel", "hle"},
        "mupen64plus-ThreadedRenderer": {"True", "False"},
        "mupen64plus-43screensize": {
            "320x240", "640x480", "960x720", "1280x960", "1440x1080", "1600x1200", "1920x1440",
            "2240x1680", "2560x1920", "2880x2160", "3200x2400", "3520x2640", "3840x2880",
        },
        "mupen64plus-EnableNativeResFactor": {"0", "1", "2", "3", "4", "5", "6", "7", "8"},
        "mupen64plus-EnableFBEmulation": {"False", "True"},
        "mupen64plus-EnableCopyAuxToRDRAM": {"False", "True"},
        "mupen64plus-EnableCopyColorToRDRAM": {"Off", "Sync", "Async", "TripleBuffer"},
        "mupen64plus-EnableCopyColorFromRDRAM": {"False", "True"},
        "mupen64plus-EnableCopyDepthToRDRAM": {"Off", "Software", "FromMem"},
        "mupen64plus-EnableLegacyBlending": {"False", "True"},
        "mupen64plus-EnableFragmentDepthWrite": {"False", "True"},
        "mupen64plus-EnableN64DepthCompare": {"False", "True", "Compatible"},
        "mupen64plus-EnableLODEmulation": {"False", "True"},
        "mupen64plus-EnableHWLighting": {"False", "True"},
        "mupen64plus-CorrectTexrectCoords": {"Off", "Auto", "Force"},
        "mupen64plus-EnableNativeResTexrects": {"Disabled", "Unoptimized", "Optimized"},
        "mupen64plus-BackgroundMode": {"Stripped", "OnePiece"},
        "mupen64plus-ForceDisableExtraMem": {"False", "True"},
        "mupen64plus-IgnoreTLBExceptions": {"False", "OnlyNotEnabled", "AlwaysIgnoreTLB"},
        "mupen64plus-CountPerOp": {"0", "1", "2", "3", "4", "5"},
        "mupen64plus-CountPerOpDenomPot": {"0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11"},
        "mupen64plus-Framerate": {"Original", "Fullspeed"},
        "mupen64plus-virefresh": {"Auto", "1500", "2200"},
        "mupen64plus-parallel-rdp-synchronous": {"True", "False"},
        "mupen64plus-parallel-rdp-upscaling": {"1x", "2x", "4x", "8x"},
        "mupen64plus-parallel-rdp-downscaling": {"disable", "1/2", "1/4", "1/8"},
        "mupen64plus-parallel-rdp-native-texture-lod": {"False", "True"},
        "mupen64plus-parallel-rdp-native-tex-rect": {"True", "False"},
        "mupen64plus-parallel-rdp-deinterlace-method": {"Bob", "Weave"},
    },
    "ppsspp": {
        "ppsspp_internal_resolution": {"480x272", "960x544", "1440x816", "1920x1088"},
        "ppsspp_skip_gpu_readbacks": {"disabled", "enabled"},
        "ppsspp_spline_quality": {"Low", "Medium", "High"},  # 1.20.4 only
        "ppsspp_io_timing_method": {"Fast", "Host", "Simulate UMD delays"},
        "ppsspp_frameskip": {"disabled", "1", "2", "3", "4", "5", "6", "7", "8"},
        "ppsspp_auto_frameskip": {"disabled", "enabled"},
        "ppsspp_frameskiptype": {"Number of frames", "Percent of FPS"},
        "ppsspp_frameskip_type": {"Number of frames", "Percent of FPS"},
        "ppsspp_frame_duplication": {"enabled", "disabled"},
        "ppsspp_fast_memory": {"enabled", "disabled"},
        "ppsspp_cpu_core": {"JIT", "IR JIT", "Interpreter"},
        "ppsspp_force_lag_sync": {"disabled", "enabled"},
        "ppsspp_lower_resolution_for_effects": {"disabled", "Safe", "Balanced", "Aggressive"},
    },
    "flycast": {
        "flycast_internal_resolution": {"640x480", "1280x960", "1920x1440"},
        "flycast_threaded_rendering": {"enabled", "disabled"},
        "flycast_alpha_sorting": {
            "per-triangle (normal)",
            "per-strip (fast, least accurate)",
            "per-pixel (accurate)",
        },
        "flycast_anisotropic_filtering": {"off", "2", "4", "8", "16"},
        "flycast_mipmapping": {"disabled", "enabled"},
        "flycast_enable_dsp": {"disabled", "enabled"},
        "flycast_delay_frame_swapping": {"disabled", "enabled"},
        "flycast_cable_type": {"TV (Composite)", "TV (RGB)", "VGA"},
        "flycast_auto_skip_frame": {"disabled", "some", "more"},
    },
    "armsx2": {
        "EmuCore/GS::HWDownloadMode": {"0", "1", "2", "3"},
        "EmuCore/GS::upscale_multiplier": {"1", "1.25", "1.5", "1.75", "2"},
        "EmuCore/GS::paltex": {"true", "false"},
        "EmuCore/GS::UserHacks": {"true", "false"},
        "EmuCore/GS::UserHacks_SkipDraw_Start": {"0", "1", "2", "3", "4", "5"},
        "EmuCore/GS::UserHacks_SkipDraw_End": {"0", "1", "2", "3", "4", "5"},
        "EmuCore/Speedhacks::EECycleRate": {"-3", "-2", "-1", "0", "1", "2", "3"},
        "EmuCore/Speedhacks::EECycleSkip": {"0", "1", "2", "3"},
        "EmuCore/Speedhacks::vuThread": {"true", "false"},
        "EmuCore/Gamefixes::OPHFlagHack": {"true", "false"},
    },
}

# Options the player paces itself, with their neutral values: tier defaults may set them only to that, a game's profile not
# at all. `core_options::retroarch_ignored` reads the same table and drops them from RetroArch's files, but a rule here
# would sit above that filter.
HOST_PACED_TABLE = ROOT / "assets/data/host-paced-options.tsv"


@functools.cache
def host_paced():
    """{core: {key: neutral value}} for every core whose options the table names."""
    where = HOST_PACED_TABLE.relative_to(ROOT)
    if not HOST_PACED_TABLE.is_file():
        fail(f"{where}: missing")
    paced = {}
    for lineno, line in enumerate(HOST_PACED_TABLE.read_text(encoding="utf-8").splitlines(), 1):
        if not line or line.startswith("#"):
            continue
        key, tab, neutral = line.partition("\t")
        core = next((c for c in CORE_OPTION_SCHEMA if key.startswith(f"{c}_")), None)
        if not tab or core is None or neutral not in CORE_OPTION_SCHEMA[core].get(key, ()):
            fail(f"{where}:{lineno}: expected a known option, a tab and one of its values")
        paced.setdefault(core, {})[key] = neutral
    if not paced:
        fail(f"{where}: names no option")
    return paced

SLUG_RE = re.compile(r"^[a-z0-9]+(?:-[a-z0-9]+)*$")
CRC_RE = re.compile(r"^[0-9A-F]{8}-[0-9A-F]{8}$")
CODE_RE = re.compile(r"^[A-Z0-9]{3,4}$")
SERIAL_RE = re.compile(r"^[A-Z0-9]{4,16}$")
INI_FILE_RE = re.compile(r"^[A-Z0-9-]{4,20}_[0-9A-F]{8}\.ini$")
DASH_RE = re.compile("\u2014|\u2013")
JARGON_RE = re.compile(
    r"(?i)\b(?:rdram|hle|lle|countperop|gliden64|parallel-rdp|parallel-rsp|rdp|rsp|microcode|framebuffer|texrect|dynarec|vulkan|gles|jit)\b"
)


def fail(msg):
    sys.exit(f"game-profiles: {msg}")


def check_text(where, field, text, no_jargon=False):
    if not isinstance(text, str) or not text.strip():
        fail(f"{where}: {field} must be a non-empty string")
    if text != text.strip():
        fail(f"{where}: {field} has leading or trailing whitespace")
    if "\n" in text or "\r" in text or "\t" in text:
        fail(f"{where}: {field} must be a single line")
    if DASH_RE.search(text):
        fail(f"{where}: {field} must not contain em/en dashes")
    if no_jargon:
        if len(text) > 120:
            fail(f"{where}: summary is too long ({len(text)} > 120 chars)")
        m = JARGON_RE.search(text)
        if m:
            fail(f"{where}: summary must be player-friendly (found emulation jargon {m.group(0)!r})")


def check_str_list(where, field, value):
    if not isinstance(value, list) or not all(isinstance(x, str) and x for x in value):
        fail(f"{where}: {field} must be a list of non-empty strings")
    return value


def validate_rule_common(where, entry, allowed_keys):
    unknown = set(entry) - allowed_keys
    if unknown:
        fail(f"{where}: unknown keys {sorted(unknown)}")
    core = entry.get("core")
    if core not in CORE_OPTION_SCHEMA:
        fail(f"{where}: unknown core {core!r} (allowed: {sorted(CORE_OPTION_SCHEMA)})")
    tiers = check_str_list(where, "tiers", entry.get("tiers"))
    if not tiers:
        fail(f"{where}: tiers must not be empty")
    seen_tiers = set()
    for t in tiers:
        if t not in TIERS:
            fail(f"{where}: unknown tier {t!r} (allowed: {list(TIER_ORDER)})")
        if t in seen_tiers:
            fail(f"{where}: duplicate tier {t!r}")
        seen_tiers.add(t)
    requires = check_str_list(where, "requires", entry.get("requires", []))
    seen_req = set()
    for r in requires:
        if r not in CAPABILITIES:
            fail(f"{where}: unknown capability {r!r} (allowed: {sorted(CAPABILITIES)})")
        if r in seen_req:
            fail(f"{where}: duplicate capability {r!r}")
        seen_req.add(r)
    options = entry.get("options")
    if not isinstance(options, dict) or not options:
        fail(f"{where}: options must be a non-empty inline table")
    schema = CORE_OPTION_SCHEMA[core]
    pairs = []
    for k, v in options.items():
        if not isinstance(k, str) or not isinstance(v, str):
            fail(f"{where}: option {k!r} must map string to string")
        if k not in schema:
            fail(f"{where}: option key {k!r} is not in the allowlist for core {core!r}")
        if v not in schema[k]:
            fail(f"{where}: option {k!r} value {v!r} is invalid for core {core!r} (allowed: {sorted(schema[k])})")
        pairs.append((k, v))
    pairs.sort(key=lambda kv: kv[0])
    return {
        "core": core,
        "tiers": [t for t in TIER_ORDER if t in seen_tiers],
        "requires_vulkan_parallel_rdp": "vulkan_parallel_rdp" in seen_req,
        "options": pairs,
    }


def low_tier_n64_picture(options):
    """The 4:3 pictures GLideN64 may draw with `options`, by what `EnableFBEmulation` ends up as. A key left out is not the
    core's default: a RetroArch file beneath the profiles or another build of the core may say either."""
    fb = options.get("mupen64plus-EnableFBEmulation")
    factor = options.get("mupen64plus-EnableNativeResFactor")
    size = options.get("mupen64plus-43screensize")
    drawn = {}
    if fb != "False":
        # The factor counts only with framebuffer emulation; 0 or nothing means the output size.
        drawn["True"] = f"{320 * int(factor)}x{240 * int(factor)}" if factor not in (None, "0") else size
    if fb != "True":
        drawn["False"] = size
    return drawn


def check_effective(where, core, tier, options):
    """`options` is what the core gets on `tier`: the tier defaults with a profile's rule laid over them."""
    for key, neutral in host_paced().get(core, {}).items():
        if options.get(key, neutral) != neutral:
            fail(f"{where}: {key!r} must stay {neutral!r} on tier {tier!r} (the player paces this core itself)")
    if core != "mupen64plus_next" or options.get("mupen64plus-rdp-plugin") == "parallel":
        return
    if tier in ("high", "ultra"):
        # The Resolution row sets only the factor, and that counts only with framebuffer emulation.
        fb = options.get("mupen64plus-EnableFBEmulation")
        if fb != "True":
            fail(
                f"{where}: tier {tier!r} {'leaves EnableFBEmulation open' if fb is None else f'has EnableFBEmulation {fb!r}'}, "
                'so the Resolution row may have no effect; set "mupen64plus-EnableFBEmulation" = "True"'
            )
    if tier == "low":
        for fb, picture in low_tier_n64_picture(options).items():
            if picture != "320x240":
                fail(
                    f"{where}: with EnableFBEmulation {fb!r} tier 'low' draws at {picture or 'the size it inherits (640x480)'}; "
                    'set "mupen64plus-EnableFBEmulation" = "True" with "mupen64plus-EnableNativeResFactor" = "1", '
                    'or "mupen64plus-43screensize" = "320x240"'
                )


def effective(tier_defaults, system, core, tier, vulkan, rules):
    """The options of one start, chosen as `game_profiles::resolve` does: every matching tier default in order, then the
    first matching rule. A rule or default without a requirement also applies where Vulkan is there."""

    def matches(entry):
        return entry["core"] == core and tier in entry["tiers"] and (vulkan or not entry["requires_vulkan_parallel_rdp"])

    merged = {}
    for td in tier_defaults:
        if td["system"] == system and matches(td):
            merged.update(td["options"])
    idx = next((i for i, rule in enumerate(rules) if matches(rule)), None)
    if idx is not None:
        merged.update(rules[idx]["options"])
    return merged, idx


def validate_effective(tier_defaults, profiles):
    """Checks what the core gets in every start: each core and tier, with and without Vulkan, for a game without a profile
    and for every profile."""
    cores = sorted({(td["system"], td["core"]) for td in tier_defaults} | {(p["system"], r["core"]) for p in profiles for r in p["rules"]})
    for system, core in cores:
        starts = [(f"{system} tier_default", [])]
        starts += [(f"{system} profile {p['id']!r}", p["rules"]) for p in profiles if p["system"] == system]
        for tier in TIER_ORDER:
            for vulkan in (False, True):
                for where, rules in starts:
                    options, idx = effective(tier_defaults, system, core, tier, vulkan, rules)
                    if rules and idx is None:
                        continue  # no rule here: the tier default alone, checked above
                    rule = "" if idx is None else f" rule[{idx}]"
                    check_effective(f"{where}{rule} ({'with' if vulkan else 'without'} Vulkan)", core, tier, options)


def normalize_words(s):
    return " ".join(re.findall(r"[a-z0-9]+", s.lower()))


def load():
    if not PROFILES_DIR.is_dir():
        fail(f"missing directory {PROFILES_DIR}")
    files = sorted(PROFILES_DIR.glob("*.toml"))
    if not files:
        fail(f"no *.toml files found in {PROFILES_DIR}")

    tier_defaults = []
    profiles = []
    seen_global_ids = {}

    for path in files:
        rel = path.relative_to(ROOT)
        try:
            data = tomllib.loads(path.read_text(encoding="utf-8"))
        except tomllib.TOMLDecodeError as exc:
            fail(f"{rel}: TOML parse error: {exc}")
        unknown_top = set(data) - TOP_KEYS
        if unknown_top:
            fail(f"{rel}: unknown top-level keys {sorted(unknown_top)}")
        meta = data.get("meta")
        if not isinstance(meta, dict) or set(meta) != META_KEYS:
            fail(f"{rel}: [meta] must define system and schema")
        system = meta["system"]
        if not isinstance(system, str) or system != path.stem:
            fail(f"{rel}: [meta].system ({system!r}) must match file stem ({path.stem!r})")
        if meta["schema"] != 1:
            fail(f"{rel}: unsupported schema {meta['schema']!r} (expected 1)")

        seen_tier_keys = set()
        for idx, td in enumerate(data.get("tier_default", [])):
            where = f"{rel} tier_default[{idx}]"
            if not isinstance(td, dict):
                fail(f"{where}: must be a table")
            norm = validate_rule_common(where, td, TIER_DEFAULT_KEYS)
            for t in norm["tiers"]:
                slot = (norm["core"], t, norm["requires_vulkan_parallel_rdp"])
                if slot in seen_tier_keys:
                    fail(f"{where}: duplicate tier_default for core={norm['core']!r} tier={t!r}")
                seen_tier_keys.add(slot)
            tier_defaults.append({"system": system, **norm})

        raw_profiles = data.get("profile", [])
        if not isinstance(raw_profiles, list) or not raw_profiles:
            fail(f"{rel}: must define at least one [[profile]]")

        seen_crcs = {}
        seen_serials = {}
        seen_codes = {}
        seen_internal = {}
        seen_titles = {}
        seen_ini_files = {}

        for idx, p in enumerate(raw_profiles):
            where = f"{rel} profile[{idx}]"
            if not isinstance(p, dict):
                fail(f"{where}: must be a table")
            unknown_p = set(p) - PROFILE_KEYS
            if unknown_p:
                fail(f"{where}: unknown keys {sorted(unknown_p)}")
            pid = p.get("id")
            if not isinstance(pid, str) or not SLUG_RE.match(pid):
                fail(f"{where}: id {pid!r} must be a lowercase kebab-case slug")
            where = f"{rel} profile {pid!r}"
            low_id = pid.lower()
            if low_id in seen_global_ids:
                fail(f"{where}: duplicate id (already defined in {seen_global_ids[low_id]})")
            seen_global_ids[low_id] = str(rel)

            title = p.get("title")
            check_text(where, "title", title)
            summary = p.get("summary")
            check_text(where, "summary", summary, no_jargon=True)
            why = p.get("why")
            check_text(where, "why", why)
            source = p.get("source")
            check_text(where, "source", source)

            crcs = check_str_list(where, "crcs", p.get("crcs", []))
            serials = check_str_list(where, "serials", p.get("serials", []))
            codes = check_str_list(where, "codes", p.get("codes", []))
            internal_names = check_str_list(where, "internal_names", p.get("internal_names", []))
            titles = check_str_list(where, "titles", p.get("titles", []))
            ini_files = check_str_list(where, "ini_files", p.get("ini_files", []))

            if not (crcs or serials or codes or internal_names or titles):
                fail(f"{where}: must specify at least one matcher (crcs, serials, codes, internal_names, titles)")

            for c in crcs:
                if not CRC_RE.match(c):
                    fail(f"{where}: invalid CRC pair {c!r} (expected XXXXXXXX-YYYYYYYY uppercase hex)")
                if c in seen_crcs:
                    fail(f"{where}: CRC {c!r} collides with profile {seen_crcs[c]!r}")
                seen_crcs[c] = pid

            for s in serials:
                if not SERIAL_RE.match(s):
                    fail(f"{where}: invalid serial {s!r} (expected 4..16 uppercase ASCII alphanumerics)")
                if s in seen_serials:
                    fail(f"{where}: serial {s!r} collides with profile {seen_serials[s]!r}")
                seen_serials[s] = pid

            for code in codes:
                if not CODE_RE.match(code):
                    fail(f"{where}: invalid cartridge code {code!r} (expected 3 or 4 uppercase ASCII alphanumerics)")
                if code in seen_codes:
                    fail(f"{where}: cartridge code {code!r} collides with profile {seen_codes[code]!r}")
                seen_codes[code] = pid

            for name in internal_names:
                norm_name = " ".join(name.upper().split())
                if not norm_name or norm_name != name:
                    fail(f"{where}: internal_name {name!r} must be trimmed uppercase single-spaced text")
                if norm_name in seen_internal:
                    fail(f"{where}: internal_name {name!r} collides with profile {seen_internal[norm_name]!r}")
                seen_internal[norm_name] = pid

            for t in titles:
                norm_t = normalize_words(t)
                if not norm_t or norm_t != t:
                    fail(f"{where}: title pattern {t!r} must be normalized lowercase words ({norm_t!r})")
                if norm_t in seen_titles:
                    fail(f"{where}: title pattern {t!r} collides with profile {seen_titles[norm_t]!r}")
                seen_titles[norm_t] = pid

            for ini in ini_files:
                if not INI_FILE_RE.match(ini):
                    fail(f"{where}: invalid ini_file {ini!r} (expected SERIAL_CRC8.ini)")
                if ini in seen_ini_files:
                    fail(f"{where}: ini_file {ini!r} collides with profile {seen_ini_files[ini]!r}")
                seen_ini_files[ini] = pid

            raw_rules = p.get("rule")
            if not isinstance(raw_rules, list) or not raw_rules:
                fail(f"{where}: must define at least one [[profile.rule]]")
            rules = []
            for r_idx, r in enumerate(raw_rules):
                r_where = f"{where} rule[{r_idx}]"
                if not isinstance(r, dict):
                    fail(f"{r_where}: must be a table")
                norm_r = validate_rule_common(r_where, r, RULE_KEYS)
                for k, _ in norm_r["options"]:
                    if k in host_paced().get(norm_r["core"], {}):
                        fail(f"{r_where}: a game's profile may not set {k!r} (the player paces this core itself)")
                rules.append(norm_r)

            profiles.append(
                {
                    "system": system,
                    "id": pid,
                    "title": title,
                    "crcs": crcs,
                    "serials": serials,
                    "codes": codes,
                    "internal_names": internal_names,
                    "titles": titles,
                    "ini_files": ini_files,
                    "summary": summary,
                    "why": why,
                    "source": source,
                    "rules": rules,
                }
            )

    validate_effective(tier_defaults, profiles)
    return tier_defaults, profiles


def rs(v):
    if isinstance(v, str):
        return '"' + v.replace("\\", "\\\\").replace('"', '\\"') + '"'
    if isinstance(v, list):
        return "&[" + ", ".join(rs(x) for x in v) + "]"
    raise TypeError(v)


def rs_tiers(tiers):
    return "&[" + ", ".join(TIERS[t] for t in tiers) + "]"


def rs_options(pairs):
    return "&[" + ", ".join(f"({rs(k)}, {rs(v)})" for k, v in pairs) + "]"


def render_rust(tier_defaults, profiles):
    out = [
        "// @generated by scripts/game-profiles-gen.py from assets/data/game-profiles/*.toml.",
        "// Edit the TOML files and run scripts/game-profiles-gen.py; tests fail if this file drifts.",
        "//! Static per-device tier defaults and per-game compatibility profiles generated from",
        "//! `assets/data/game-profiles/*.toml`.",
        "",
        "use crate::device_tier::DeviceTier;",
        "",
        "/// Per-core option defaults for one or more device tiers, applied beneath per-game profiles.",
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]",
        "pub struct TierDefault {",
        "    pub system: &'static str,",
        "    pub core: &'static str,",
        "    pub tiers: &'static [DeviceTier],",
        "    pub requires_vulkan_parallel_rdp: bool,",
        "    pub options: &'static [(&'static str, &'static str)],",
        "}",
        "",
        "/// One rule inside a game profile; the first rule matching core, tier, and capabilities wins.",
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]",
        "pub struct ProfileRule {",
        "    pub core: &'static str,",
        "    pub tiers: &'static [DeviceTier],",
        "    pub requires_vulkan_parallel_rdp: bool,",
        "    pub options: &'static [(&'static str, &'static str)],",
        "}",
        "",
        "/// One declarative per-game compatibility profile.",
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]",
        "pub struct GameProfile {",
        "    pub system: &'static str,",
        "    pub id: &'static str,",
        "    pub title: &'static str,",
        "    pub crcs: &'static [&'static str],",
        "    pub serials: &'static [&'static str],",
        "    pub codes: &'static [&'static str],",
        "    pub internal_names: &'static [&'static str],",
        "    pub titles: &'static [&'static str],",
        "    pub ini_files: &'static [&'static str],",
        "    pub summary: &'static str,",
        "    pub why: &'static str,",
        "    pub source: &'static str,",
        "    pub rules: &'static [ProfileRule],",
        "}",
        "",
        "pub const TIER_DEFAULTS: &[TierDefault] = &[",
    ]
    for td in tier_defaults:
        out.append("    TierDefault {")
        out.append(f"        system: {rs(td['system'])},")
        out.append(f"        core: {rs(td['core'])},")
        out.append(f"        tiers: {rs_tiers(td['tiers'])},")
        out.append(f"        requires_vulkan_parallel_rdp: {'true' if td['requires_vulkan_parallel_rdp'] else 'false'},")
        out.append(f"        options: {rs_options(td['options'])},")
        out.append("    },")
    out.append("];")
    out.append("")
    out.append("pub const PROFILES: &[GameProfile] = &[")
    for p in profiles:
        out.append("    GameProfile {")
        out.append(f"        system: {rs(p['system'])},")
        out.append(f"        id: {rs(p['id'])},")
        out.append(f"        title: {rs(p['title'])},")
        out.append(f"        crcs: {rs(p['crcs'])},")
        out.append(f"        serials: {rs(p['serials'])},")
        out.append(f"        codes: {rs(p['codes'])},")
        out.append(f"        internal_names: {rs(p['internal_names'])},")
        out.append(f"        titles: {rs(p['titles'])},")
        out.append(f"        ini_files: {rs(p['ini_files'])},")
        out.append(f"        summary: {rs(p['summary'])},")
        out.append(f"        why: {rs(p['why'])},")
        out.append(f"        source: {rs(p['source'])},")
        out.append("        rules: &[")
        for r in p["rules"]:
            out.append("            ProfileRule {")
            out.append(f"                core: {rs(r['core'])},")
            out.append(f"                tiers: {rs_tiers(r['tiers'])},")
            out.append(f"                requires_vulkan_parallel_rdp: {'true' if r['requires_vulkan_parallel_rdp'] else 'false'},")
            out.append(f"                options: {rs_options(r['options'])},")
            out.append("            },")
        out.append("        ],")
        out.append("    },")
    out.append("];")
    out.append("")
    return "\n".join(out)


def main():
    check = sys.argv[1:] == ["--check"]
    if sys.argv[1:] not in ([], ["--check"]):
        sys.exit(__doc__)
    tier_defaults, profiles = load()
    want = render_rust(tier_defaults, profiles).encode("utf-8")
    stale = not RUST.exists() or RUST.read_bytes() != want
    if check:
        if stale:
            print(
                f"{RUST.relative_to(ROOT)} differs from assets/data/game-profiles/*.toml: run scripts/game-profiles-gen.py",
                file=sys.stderr,
            )
            sys.exit(1)
        sys.exit(0)
    if stale:
        RUST.write_bytes(want)
        print(f"wrote {RUST.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
