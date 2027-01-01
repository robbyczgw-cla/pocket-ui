//! "The case knows where you are" (docs/user/library.md, "Where you are in the game"): one short line read out of a
//! game's own battery save ("8 badges · Charizard Lv. 45 · game clock 31:12", "62% items · game clock 4:31", "43 of 96 exits"), shown
//! on the back of its box, beside Continue and on the "Where was I?" card. No setting, no account, no network.
//!
//! This module is the reading: which releases are known ([`RELEASES`], by the CRC-32 of the ROM as No-Intro lists
//! it), and for each the save's layout, checked with the game's own checksum before a single value is believed.
//! Anything else (a hack, a translation, a revision not listed, a save the game itself would call damaged, a value
//! the game can't have) reads as nothing, never as a wrong line. Only battery saves (`.srm`/`.sav`), never save
//! states: the same bytes on every device and every emulator. Files, the cache and the thread are
//! `case_knows_read`'s.
//!
//! Where the layouts come from (read 2026-11-13; facts only, no code taken):
//! * Pokémon, generations 1 to 3: PKHeX (`SAV1Offsets`, `SAV2Offsets`, `SAV3`, `SaveBlock3*`, `PK3`,
//!   `StringConverter1/2/3`), the pret disassemblies for the sector footer.
//! * Super Metroid: the community disassembly of the US ROM (bank logs): `$81:8000` (save), `$81:812B` (slot offsets), `$81:A23C` (selected slot),
//!   `$8B:E627` (the ending's item percentage).
//! * Metroid: Zero Mission: the metroidret decomp (`struct Sram`, `SramWrite_HeaderAndGameInfo`,
//!   `ChozodiaEscapeGetItemCountAndEndingNumber`, `sTankIncreaseAmount`), offsets taken by compiling its headers with
//!   every struct on 4 bytes, as the game's compiler lays them out.
//! * Super Mario 64: n64decomp/sm64 (`struct SaveBuffer`, `verify_save_block_signature`, `save_file_get_total_star_count`).
//! * Ocarina of Time: zeldaret/oot (`include/save.h` with its offsets, `include/item.h`, `z_sram.c`).
//! * Majora's Mask (USA): zeldaret/mm (`include/z64save.h` with its offsets, `z_sram_NES.c`: flash pages, sizes,
//!   `Sram_CalcChecksum`, the file select's reading; `z64item.h`).
//! * Paper Mario: pmret/papermario (`fio.c`, `struct SaveData`, `SaveGlobals`, `SaveMetadata`, `filemenu_main.c`).
//! * Mario Kart 64: n64decomp/mk64 (`include/save_data.h`, `save.c` with its two check bytes).
//! * Star Fox 64: sonicdcer/sf64 (`include/sf64save.h`, `engine/fox_save.c`).
//! * Diddy Kong Racing: DavidSM64/Diddy-Kong-Racing (`include/save_layout.h`, `src/save_data.c`).
//! * Final Fantasy III (USA): everything8215/ff6 (`menu/save.asm`: slots, checksum, chosen slot), Data Crystal's RAM
//!   map (characters, parties, play time).
//! * EarthBound: Herringway/ebsrc (`include/structs.asm` with its offsets, `system/saves/` checksums).
//! * Link's Awakening DX: zladx/LADX-Disassembly (`constants/memory/sram.asm`, `wram.asm` with its addresses).
//! * Oracle of Ages and Oracle of Seasons (USA): Stewmath/oracles-disasm (`code/fileManagement.s`: places, checksum,
//!   the games' strings; `include/wram.s` with its addresses for each game).
//! * The Minish Cap: zeldaret/tmc (`save.c`: places, status, checksum; `save.h`: `SaveFile`, `SaveHeader`;
//!   `playerUtils.c`: `GetInventoryValue`; `item.h`).
//! * Pokémon, generations 4 and 5 (DS): PKHeX (`SAV4`, `SAV4DP`, `SAV4Pt`, `SAV4HGSS`, `SAV4BlockDetection`,
//!   `SAV5`, `SaveBlockAccessor5BW`/`B2W2`, `PlayerData5`, `Misc5`, `PokeCrypto`, `PK4`, `PK5`, `StringConverter4Util`,
//!   `StringConverter5`, `Checksums.CRC16_CCITT`); the block footers and CRC checked against a real HeartGold save.
//! * Super Mario World: SMWDisX, `SaveTheGame`, `VerifySaveFile`, `DrawFileExitCount`; the same offsets in U, E, J.
//! * Fire Emblem (USA) and The Sacred Stones (USA): the matching decomps 7ucina/fireemblem7u and
//!   FireEmblemUniverse/fireemblem8u (`sram-layout.h`/`gbafe/save.h`, `bmsave-lib.c`: header, block entries, magics,
//!   `Checksum16`; `Checksum32` in `crt0.s`/`arm.s`; `struct PlaySt`, `constants/chapters.h`, `savemenu.c` for the
//!   modes, `time.c` for the clock).
//! * Donkey Kong Country 1, 2, 3 (USA): Yoshifanatic1's DKC1 disassembly (`CODE_B896AC`/`B896D6`: the check,
//!   the file built at $7E:79FC with "ARER" and the share at +0x0E), p4plus2/DKC2-disassembly (`sram.asm`,
//!   `structs.asm` `save_file`, `validate_save_file`, the save at `$BB:C651`), BlueImp78/DKC3-Disassembly (`bank_80.asm`
//!   `CODE_809141`/`809177`, the file's clock and share at `$80:9250`).
//! * Chrono Trigger (USA): Data Crystal's RAM map (its SRAM part: slots, "last save", party, play time), the save
//!   editors mcred/chrono-trigger-save-editor and mikearnos/snessum (the sum from the slot's end with the carry, the
//!   used mark 0xE41B, the names' letters, the characters' blocks); the sum checked against their real test saves.
//! * Golden Sun and The Lost Age: Shmargus/GSRecomp, built from the games' own routines (`save_files_picker.h`,
//!   `gs_save.cpp`, `save_files_tbs.h`, `tla_save_files.cpp`: "CAMELOT" records, the byte sum, the newer copy, the
//!   file screen's leader and level); the clock where the games' own file screens read it (a test save in the games).
//! * Kirby & the Amazing Mirror (USA): the matching decomp jiangzhengwenjz/katam (`save.c`: the two kinds of block,
//!   their places, the copies and `CalculateSaveChecksum`; `save.h`, `treasures.h`/`treasures.c`: the shards' bits; the
//!   blocks' parts by their sizes in the ROM's own table `gWorldProps`).
//! * Super Mario RPG (USA): Yoshifanatic1's disassembly (`BWRAM_Map_SMRPG.asm`, the save routine and its sum), checked
//!   against the ROM and against a save the game wrote in a headless emulator.
//! * Lufia II (USA): the game's save, load and random-number routines read from the ROM (`$80:82E7`, `$80:914B`),
//!   Cellenseres/Lufia2Decomp; checked against saves the game wrote.
//! * Pokémon Mystery Dungeon: Red Rescue Team (USA): pret/pmd-red (`save.c`: the copies, `ValidateChecksum`, the
//!   magic; `data_serializer.c`, `pokemon_3.c`, `play_time.c`: the bit streams); checked against a save the game wrote.
//! * Final Fantasy VI Advance (USA): Janne Hellas' FF6 save importer (its checksum updater and the slot it writes) and
//!   the SNES editor FF3h for the shared slot; the party and the slot saved last from saves the game wrote.
//! * Tactics Ogre: The Knight of Lodis (USA): jiangzhengwenjz/totkol (`sub_08002694`, `sub_08002A24`, `sub_080030E0`:
//!   the sectors, the CRC, the newest save; `sub_0815267C`: the file screen's summary); checked against a save the game wrote.
//! * Breath of Fire II (USA): the game's save and load routines read from the ROM (`$C0:3847`: the three slots, the
//!   "SAN!BOF2" mark, the word sum; the file select's hero); checked against a save the game wrote.
//! * Mario & Luigi: Superstar Saga (USA): jellees/mlss (`common.h`: `SaveSlot`, `SaveSlotData`; the load and save
//!   routines `sub_81233B4`, `sub_8123BA8`: "MALRPG", the files' marks and sums; the play time); the brothers' levels
//!   where the game's LOAD screen reads them, found with a save the game wrote.
//! * Mother 3 (Japan, played with the English fan translation): Data Crystal's SRAM map and the Kurausukun/mother3
//!   decomp (`sub_08052184`: the banks, `sub_08001DC8`: the sum); the Load screen's summaries in the game's own bank,
//!   the translation's letters and the file saved last found with saves the game wrote.
//! * Banjo-Kazooie: banjo.decomp/banjo-kazooie (`savedata_init`, `gameFile_8033CE40`, `jiggyscore.c`, the notes' and
//!   clock's fields in `code_BEF20.c`, `gameSelect.c`), bryc/rare-n64-chksm for the sum; checked against saves the game
//!   wrote (USA Rev 1) and its game select.
//! * Metroid Fusion: metroidret/mf (`sSaveDataSramPointers`, `struct Equipment`, `struct InGameTimer`, the ending's
//!   `completionPercentage`); the file's checks, places and the file chosen last from saves the game wrote (its own save
//!   routine, `Sram_QuickSave`, called from the pause screen's debug page), as in Zero Mission.
//! * GoldenEye 007: n64decomp/007 (`file2.c`: `save_data`, the slots at `joyGamePakLongWrite`, `fileValidateSaves`,
//!   `fileGetSaveStageDifficultyTime`, `fileGetHighestStageDifficultyCompletedForFolder`, `fileIs007ModeUnlocked`;
//!   `front.c`: the folder select's text and `mission_folder_setup_entries`); checked against saves the game wrote.
//! * A Link to the Past: snesrev/zelda3, `select_file.c` (`Intro_CheckCksum`, the `0x55AA` mark), `variables.h`.
//! * PlayStation 1 classics (`case_knows_ps1`): Xeeynamo/sotn-decomp (Symphony of the Night), myst6re/hyne (FF8),
//!   thekojac304/ffix-save-converter (FF9), adamrt/fft_decomp (FFT), giuse94/PSDX and socram8888/tonyhax (Crash 2),
//!   TheMobyCollective/spyro-1 (Spyro), FoxdieTeam/mgs_reversing and bakkerme/memcard-manager (MGS), MeganGrass/bio2-ds (RE2),
//!   and, each beside RyudoSynbios/game-tools-collection: wurlyfox/c1 (Crash Bandicoot, `card.c`), CTR-tools/CTR-ModSDK
//!   (Crash Team Racing, `namespace_Memcard.h`), Vatuu/silent-hill-decomp (Silent Hill, `memcard.h`),
//!   TheSaltsmith69/chronocross_decomp (Chrono Cross, `menu.h`, `card.c`), Arsunt/TR2Main (Tomb Raider II, `START_INFO`).
//! * Mega Drive, GBA, SNES, NES and GB classics: sonicretro/skdisasm (Sonic 3 & Knuckles), LoadsOfBytes/cvaos-decomp
//!   (Aria of Sorrow), brunovalads/yoshisisland-disassembly (Yoshi's Island), mogue/SNES-SRM-Checksum-Fix (Secret of Mana),
//!   aldonunez/zelda1-disassembly (The Legend of Zelda), stag019/marioland2 (Super Mario Land 2), and
//!   RyudoSynbios/game-tools-collection (Advance Wars).
//! * More GBA and DS classics (`case_knows_portable`), RyudoSynbios/game-tools-collection a second source for most:
//!   - evandixon/SkyEditor.SaveEditor and pret/pmd-sky (Explorers of Sky, Blue Rescue Team);
//!   - Wangblows2000/Sonic-Rush-Decomp (`SaveData_SelectLatestSlot`, `SaveData_ReadSlotPair`);
//!   - SAT-R/sa2 and SAT-R/sa3 (Sonic Advance 1 to 3);
//!   - game-tools-collection alone (Wario Land 4);
//!   - Pheenoh/khcom (Chain of Memories: `SaveVerifyBlock`, `SaveChecksum`);
//!   - nikitaluger/CastlevaniaCotMDecomp (Circle of the Moon: `calcSaveChecksum`, `isSaveSlotValid`);
//!   - pret/pokepinballrs (Pokémon Pinball: Ruby & Sapphire: `struct SaveData`, `src/save.c`).
//! * More N64, SNES, NES, Game Boy and Mega Drive classics (`case_knows_retro`), RyudoSynbios/game-tools-collection a
//!   second source for all:
//!   - cxd4/tooie-save-edit and Isotarge/ScriptHawk (`games/bt.lua`), bryc/rare-n64-chksm (Banjo-Tooie);
//!   - the Donkey Kong 64 Randomizer (`base-hack/include/flags.h`: the keys' flags);
//!   - inspectredc/fzerox (F-Zero X: `fzx_save.h`, `save.c`);
//!   - VetriTheRetri/ssb-decomp-re (Super Smash Bros.: `LBBackupData`, `lbbackup.c`);
//!   - mariopartyrd/marioparty (Mario Party: `src/eeprom.c`, `GWCOMMON`);
//!   - the USA ROM's own routines (Super Mario Kart `C1:DB5C`, Wario Land II bank 0x21, Kirby's Adventure);
//!   - Entroper/FF1Disassembly (Final Fantasy), Nathan-R-Og/kirbyadventure (Kirby's Adventure);
//!   - Kak2X/wl (Wario Land), ElectroDeoxys/warioland3 (Wario Land 3), pret/poketcg (`src/sram.asm`);
//!   - ShiningForceCentral/SF1DISASM (Shining Force: `FORCE_OFFSET_LEVEL`, `allyName`).

/// The games this reads, by the layout of their save.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Pokémon Red, Blue and Yellow.
    Gen1,
    /// Pokémon Gold and Silver.
    GoldSilver,
    Crystal,
    RubySapphire,
    Emerald,
    FireRedLeafGreen,
    SuperMetroid,
    /// Metroid: Zero Mission (GBA).
    ZeroMission,
    MarioWorld,
    /// Super Mario All-Stars + Super Mario World: Super Mario World's files.
    AllStarsWorld,
    LinkToThePast,
    /// Super Mario 64 (its EEPROM).
    Mario64,
    /// The Legend of Zelda: Ocarina of Time (its SRAM).
    Ocarina,
    /// The Legend of Zelda: Majora's Mask.
    MajorasMask,
    /// Paper Mario (its flash).
    PaperMario,
    /// Mario Kart 64 (its EEPROM).
    MarioKart64,
    /// Star Fox 64 / Lylat Wars (its EEPROM).
    StarFox64,
    /// Diddy Kong Racing (its EEPROM).
    DiddyKongRacing,
    /// Final Fantasy III (USA), the sixth Final Fantasy.
    FinalFantasy6,
    EarthBound,
    /// The Legend of Zelda: Link's Awakening DX.
    LinksAwakening,
    /// The Legend of Zelda: The Minish Cap.
    MinishCap,
    /// The Legend of Zelda: Oracle of Ages, Oracle of Seasons.
    OracleOfAges,
    OracleOfSeasons,
    /// Fire Emblem (GBA, the seventh: Lyn's, Eliwood's and Hector's stories).
    FireEmblem7,
    /// Fire Emblem: The Sacred Stones (the eighth).
    FireEmblem8,
    /// Donkey Kong Country 1, 2 and 3 (SNES).
    DonkeyKong1,
    DonkeyKong2,
    DonkeyKong3,
    ChronoTrigger,
    /// Golden Sun and Golden Sun: The Lost Age (GBA).
    GoldenSun,
    GoldenSunLostAge,
    /// Kirby & the Amazing Mirror (GBA).
    KirbyMirror,
    /// Super Mario RPG: Legend of the Seven Stars (SNES).
    MarioRpg,
    /// Lufia II: Rise of the Sinistrals (SNES).
    Lufia2,
    /// Pokémon Mystery Dungeon: Red Rescue Team (GBA).
    MysteryDungeonRed,
    /// Final Fantasy VI Advance (GBA).
    FinalFantasy6Advance,
    /// Tactics Ogre: The Knight of Lodis (GBA).
    TacticsOgre,
    /// Breath of Fire II (SNES).
    BreathOfFire2,
    /// Mario & Luigi: Superstar Saga (GBA).
    SuperstarSaga,
    /// Mother 3 (GBA), with the fan translation into English.
    Mother3,
    /// Banjo-Kazooie (N64, its EEPROM).
    BanjoKazooie,
    /// Metroid Fusion (GBA).
    MetroidFusion,
    /// GoldenEye 007 (N64, its EEPROM).
    GoldenEye,
    /// Pokémon Diamond and Pearl (DS).
    DiamondPearl,
    Platinum,
    /// Pokémon HeartGold and SoulSilver.
    HeartGoldSoulSilver,
    /// Pokémon Black and White.
    BlackWhite,
    /// Pokémon Black 2 and White 2.
    BlackWhite2,
    /// Final Fantasy VII (PlayStation 1 memory card).
    FinalFantasy7,
    /// Castlevania: Symphony of the Night (PlayStation 1 memory card).
    SymphonyOfTheNight,
    /// Final Fantasy VIII (PlayStation 1 memory card).
    FinalFantasy8,
    /// Final Fantasy IX (PlayStation 1 memory card).
    FinalFantasy9,
    /// Final Fantasy Tactics (PlayStation 1 memory card).
    FinalFantasyTactics,
    /// Crash Bandicoot 2: Cortex Strikes Back (PlayStation 1 memory card).
    CrashBandicoot2,
    /// Spyro the Dragon (PlayStation 1 memory card).
    Spyro1,
    /// Metal Gear Solid (PlayStation 1 memory card).
    MetalGearSolid,
    /// Resident Evil 2 (PlayStation 1 memory card).
    ResidentEvil2,
    /// Sonic the Hedgehog 3 & Knuckles (Mega Drive lock-on FRAM).
    Sonic3Knuckles,
    /// Castlevania: Aria of Sorrow (GBA SRAM).
    AriaOfSorrow,
    /// Super Mario World 2: Yoshi's Island (SNES Super FX SRAM).
    YoshisIsland,
    /// Secret of Mana (SNES SRAM).
    SecretOfMana,
    /// The Legend of Zelda (NES battery RAM).
    Zelda1,
    /// Super Mario Land 2: 6 Golden Coins (GB SRAM).
    MarioLand2,
    /// Advance Wars (GBA 64 KiB flash).
    AdvanceWars,
    /// Pokémon Mystery Dungeon: Explorers of Sky (DS).
    ExplorersOfSky,
    /// Pokémon Mystery Dungeon: Blue Rescue Team (DS), saved as the Red one.
    MysteryDungeonBlue,
    /// Sonic Rush (DS).
    SonicRush,
    /// Sonic Advance (GBA 64 KiB flash).
    SonicAdvance,
    /// Sonic Advance 2 (GBA 64 KiB flash).
    SonicAdvance2,
    /// Sonic Advance 3 (GBA 64 KiB flash).
    SonicAdvance3,
    /// Wario Land 4 (GBA SRAM).
    WarioLand4,
    /// Kingdom Hearts: Chain of Memories (GBA SRAM).
    ChainOfMemories,
    /// Castlevania: Circle of the Moon (GBA SRAM).
    CircleOfTheMoon,
    /// Pokémon Pinball: Ruby & Sapphire (GBA SRAM).
    PinballRubySapphire,
    /// Crash Bandicoot, the first (PlayStation 1 memory card).
    CrashBandicoot,
    /// CTR: Crash Team Racing (PlayStation 1 memory card).
    CrashTeamRacing,
    /// Silent Hill (PlayStation 1 memory card).
    SilentHill,
    /// Chrono Cross (PlayStation 1 memory card).
    ChronoCross,
    /// Tomb Raider II (PlayStation 1 memory card).
    TombRaider2,
    /// Banjo-Tooie (N64, its EEPROM).
    BanjoTooie,
    /// Donkey Kong 64 (its EEPROM).
    DonkeyKong64,
    /// F-Zero X (N64, its SRAM).
    FZeroX,
    /// Super Smash Bros. (N64, its SRAM).
    SmashBros64,
    /// Mario Party, the first (N64, its EEPROM).
    MarioParty,
    /// Super Mario Kart (SNES).
    SuperMarioKart,
    /// Super Punch-Out!! (SNES).
    SuperPunchOut,
    /// ActRaiser (SNES).
    ActRaiser,
    /// Final Fantasy, the first (NES).
    FinalFantasy1,
    /// Kirby's Adventure (NES).
    KirbysAdventure,
    /// Wario Land: Super Mario Land 3 (GB).
    WarioLand1,
    /// Wario Land II (GB).
    WarioLand2,
    /// Wario Land 3 (GBC).
    WarioLand3,
    /// Pokémon Trading Card Game (GBC).
    PokemonTradingCardGame,
    /// Shining Force (Mega Drive).
    ShiningForce,
}

/// A release's language, for the letters of a Pokémon's name (the Game Boy games' tables differ a little).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    En,
    De,
    Fr,
    Es,
    It,
}

/// One ROM pocket-ui reads the save of: its CRC-32 as No-Intro lists it (the file without a copier header).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Release {
    pub crc: u32,
    pub kind: Kind,
    pub lang: Lang,
    /// The No-Intro name, for the docs and the tests.
    pub name: &'static str,
}

impl Release {
    /// Whether pocket-ui shows a line for this release. Only games whose reader was checked against saves the game
    /// itself wrote (docs/CASE-KNOWS.md, "Checked against the games"), and only the region checked: a USA ROM. One
    /// region's versions and revisions share their save code. The others keep their reading and their tests and come
    /// back here once a save the game made confirms them: a wrong line is worse than none.
    pub fn verified(&self) -> bool {
        CHECKED_KEYS.contains(&self.crc) || self.checked_by_region()
    }

    /// The rule of the games checked before releases were unlocked one by one ([`CHECKED_KEYS`]).
    fn checked_by_region(&self) -> bool {
        // Every kind but the Japanese-only ones is here now (15.11.): checked against saves the games wrote, Paper Mario,
        // Majora's Mask, Diddy Kong Racing and Golden Sun with the games made to save headless, Super Mario World and the
        // DS games with saves real players shared, read as the games' own screens show them. A game added later shows
        // nothing until its row is here.
        let checked = matches!(
            self.kind,
            Gen1 | GoldSilver
                | Crystal
                | RubySapphire
                | Emerald
                | FireRedLeafGreen
                | SuperMetroid
                | ZeroMission
                | AllStarsWorld
                | LinkToThePast
                | Mario64
                | Ocarina
                | MarioKart64
                | StarFox64
                | FinalFantasy6
                | EarthBound
                | LinksAwakening
                | MinishCap
                | OracleOfAges
                | OracleOfSeasons
                | FireEmblem7
                | FireEmblem8
                | DonkeyKong1
                | DonkeyKong2
                | DonkeyKong3
                | ChronoTrigger
                | KirbyMirror
                | MarioRpg
                | Lufia2
                | MysteryDungeonRed
                | FinalFantasy6Advance
                | TacticsOgre
                | BreathOfFire2
                | SuperstarSaga
                | Mother3
                | MarioWorld
                | PaperMario
                | MajorasMask
                | DiddyKongRacing
                | GoldenSun
                | GoldenSunLostAge
                | DiamondPearl
                | Platinum
                | HeartGoldSoulSilver
                | BlackWhite
                | BlackWhite2
                | BanjoKazooie
                | MetroidFusion
                | GoldenEye
                | FinalFantasy7
                | SymphonyOfTheNight
                | FinalFantasy8
                | FinalFantasy9
                | FinalFantasyTactics
                | CrashBandicoot2
                | Spyro1
                | MetalGearSolid
                | ResidentEvil2
                | Sonic3Knuckles
                | AriaOfSorrow
                | YoshisIsland
                | SecretOfMana
                | Zelda1
                | MarioLand2
                | AdvanceWars
        );
        // Mother 3 never came out in the USA: the fan translation's ROM that was checked is its release here.
        // Verified European/German/Spanish releases below were checked directly against saves written by those games.
        let extra_region = match self.kind {
            Mother3 => true,
            DiddyKongRacing | FinalFantasy7 | SymphonyOfTheNight | CrashBandicoot2 | Spyro1 | Sonic3Knuckles
            | AriaOfSorrow | AdvanceWars => self.name.contains("(Europe"),
            FinalFantasy8 | FinalFantasy9 | SecretOfMana => {
                self.name.contains("(Europe") || self.name.contains("(Germany)")
            }
            MetalGearSolid => self.name.contains("(Europe") || self.name.contains("(Spain)"),
            _ => false,
        };
        checked && (self.name.contains("USA") || extra_region)
    }
}

/// Releases unlocked one by one, by their key in [`RELEASES`]. A layout added since the region rule above goes here,
/// once a save that very release wrote reads as its own screen shows it; "USA" in its name unlocks nothing.
const CHECKED_KEYS: &[u32] = &[
    0x63F7_0FD8, // Sonic Advance (USA)
    0x7EFE_E7F7, // Sonic Advance 2 (USA)
    0xD614_1609, // Wario Land 4 (USA, Europe)
    0xD031_CE67, // Kingdom Hearts: Chain of Memories (USA)
    0x1CC0_59A4, // Castlevania: Circle of the Moon (USA)
    0xB992_A3C0, // Pokémon Pinball: Ruby & Sapphire (USA)
];

const fn r(crc: u32, kind: Kind, lang: Lang, name: &'static str) -> Release {
    Release { crc, kind, lang, name }
}

/// A DS release, by the four-letter game code of its cartridge header instead of a CRC (see [`ds_key`]).
const fn ds(code: &[u8; 4], kind: Kind, lang: Lang, name: &'static str) -> Release {
    r(u32::from_be_bytes(*code), kind, lang, name)
}

/// A DS game's key in [`RELEASES`]: its game code ("CPUE"), from the first 0x160 bytes of the ROM, when the header's
/// own CRC-16 is right. DS Pokémon ROMs are 64 to 512 MiB, more than the identify cache reads through (`rom_id::MAX_HASH`),
/// and trimmed dumps never match No-Intro's sum; the code is the same in every revision and every dump.
pub fn ds_key(header: &[u8]) -> Option<u32> {
    let h = header.get(..0x160)?;
    let sum = h[..0x15E].iter().fold(0xFFFFu16, |mut c, &b| {
        c ^= b as u16;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xA001 } else { c >> 1 };
        }
        c
    });
    (sum == u16le(h, 0x15E) && h[0x0C..0x10].iter().all(u8::is_ascii_alphanumeric)).then(|| u32::from_be_bytes([h[0x0C], h[0x0D], h[0x0E], h[0x0F]]))
}

/// Normalized PlayStation 1 disc serials mapped to their 4-byte [`RELEASES`] keys.
const PS1_SERIALS: &[(&str, &[u8; 4])] = &[
    ("SCUS94163", b"FF7U"), ("SCUS94164", b"FF7U"), ("SCUS94165", b"FF7U"),
    ("SCES00867", b"FF7E"), ("SCES10867", b"FF7E"), ("SCES20867", b"FF7E"),
    ("SLUS00067", b"STNU"), ("SLUS00067GHA", b"STNU"),
    ("SLES00524", b"STNE"),
    ("SLUS00892", b"FF8U"), ("SLUS00908", b"FF8U"), ("SLUS00909", b"FF8U"), ("SLUS00910", b"FF8U"),
    ("SLES02080", b"FF8E"), ("SLES12080", b"FF8E"), ("SLES22080", b"FF8E"), ("SLES32080", b"FF8E"),
    ("SCES02080", b"FF8E"), ("SCES12080", b"FF8E"), ("SCES22080", b"FF8E"), ("SCES32080", b"FF8E"),
    ("SLES02081", b"FF8F"), ("SLES12081", b"FF8F"), ("SLES22081", b"FF8F"), ("SLES32081", b"FF8F"),
    ("SLES02082", b"FF8D"), ("SLES12082", b"FF8D"), ("SLES22082", b"FF8D"), ("SLES32082", b"FF8D"),
    ("SLES02083", b"FF8I"), ("SLES12083", b"FF8I"), ("SLES22083", b"FF8I"), ("SLES32083", b"FF8I"),
    ("SLES02084", b"FF8S"), ("SLES12084", b"FF8S"), ("SLES22084", b"FF8S"), ("SLES32084", b"FF8S"),
    ("SLUS01251", b"FF9U"), ("SLUS01295", b"FF9U"), ("SLUS01296", b"FF9U"), ("SLUS01297", b"FF9U"),
    ("SLES02965", b"FF9E"), ("SLES12965", b"FF9E"), ("SLES22965", b"FF9E"), ("SLES32965", b"FF9E"),
    ("SLES02966", b"FF9F"), ("SLES12966", b"FF9F"), ("SLES22966", b"FF9F"), ("SLES32966", b"FF9F"),
    ("SLES02967", b"FF9D"), ("SLES12967", b"FF9D"), ("SLES22967", b"FF9D"), ("SLES32967", b"FF9D"),
    ("SLES02968", b"FF9I"), ("SLES12968", b"FF9I"), ("SLES22968", b"FF9I"), ("SLES32968", b"FF9I"),
    ("SLES02969", b"FF9S"), ("SLES12969", b"FF9S"), ("SLES22969", b"FF9S"), ("SLES32969", b"FF9S"),
    ("SCUS94221", b"FFTU"),
    ("SCUS94154", b"CB2U"),
    ("SCES00967", b"CB2E"),
    ("SCUS94228", b"SP1U"), ("SCUS94228CE", b"SP1U"),
    ("SCES01438", b"SP1E"),
    ("SLUS00594", b"MGSU"), ("SLUS00776", b"MGSU"), ("SLUS80594", b"MGSU"),
    ("SLES01370", b"MGSE"), ("SLES11370", b"MGSE"),
    ("SLES01506", b"MGSF"), ("SLES11506", b"MGSF"),
    ("SLES01507", b"MGSD"), ("SLES11507", b"MGSD"),
    ("SLES01508", b"MGSI"), ("SLES11508", b"MGSI"),
    ("SLES01734", b"MGSS"), ("SLES11734", b"MGSS"),
    ("SLUS00421", b"RE2U"), ("SLUS00592", b"RE2U"),
    ("SLUS00748", b"RE2D"), ("SLUS00756", b"RE2D"),
    ("SLES00972", b"RE2E"), ("SLES10972", b"RE2E"),
    ("SLES00973", b"RE2F"), ("SLES10973", b"RE2F"),
    ("SLES00974", b"RE2G"), ("SLES10974", b"RE2G"),
    ("SLES00975", b"RE2I"), ("SLES10975", b"RE2I"),
    ("SLES00976", b"RE2S"), ("SLES10976", b"RE2S"),
    ("SCUS94900", b"CB1U"),
    ("SCES00344", b"CB1E"),
    ("SCUS94426", b"CTRU"),
    ("SCES02105", b"CTRE"),
    ("SLUS00707", b"SH1U"),
    ("SLES01514", b"SH1E"),
    ("SLUS01041", b"CCRU"), ("SLUS01080", b"CCRU"),
    ("SLUS00437", b"TR2U"),
    ("SLES00718", b"TR2E"),
];

/// A PlayStation 1 game's key in [`RELEASES`], from its normalized disc serial (`disc_serial::serial_for`,
/// e.g. `"SCUS94163"` for Final Fantasy VII Disc 1 USA). Disc images are never CRC-32 hashed whole.
pub fn ps1_key(serial: &str) -> Option<u32> {
    let clean: String = serial.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect();
    PS1_SERIALS
        .iter()
        .find(|&&(s, _)| s == clean)
        .map(|&(_, code)| u32::from_be_bytes(*code))
}

/// Deterministic 64-bit signature of the active release and PS1 serial tables (including verification flags).
/// Stored in `case-knows.tsv` so negative `-` cache entries invalidate automatically whenever an update adds or
/// enables releases.
pub fn releases_signature() -> u64 {
    signature_with(Release::verified)
}

pub(crate) fn signature_with(shown: impl Fn(&Release) -> bool) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    let feed = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h ^= b as u64;
            *h = h.wrapping_mul(0x0000_0100_0000_01B3);
        }
    };
    feed(&mut h, b"case-knows-releases-v2");
    feed(&mut h, &(RELEASES.len() as u64).to_le_bytes());
    for r in RELEASES {
        feed(&mut h, &r.crc.to_le_bytes());
        feed(&mut h, &(r.kind as u32).to_le_bytes());
        feed(&mut h, &(r.lang as u32).to_le_bytes());
        feed(&mut h, &[shown(r) as u8]);
        feed(&mut h, r.name.as_bytes());
        feed(&mut h, &[0]);
    }
    feed(&mut h, &(PS1_SERIALS.len() as u64).to_le_bytes());
    for &(serial, code) in PS1_SERIALS {
        feed(&mut h, serial.as_bytes());
        feed(&mut h, code);
        feed(&mut h, &[0]);
    }
    h
}

use Kind::*;
use Lang::*;

/// Every release read, from libretro-database's No-Intro lists (2026-11-13). Japanese releases are left out: their
/// saves are laid out differently. Re-releases (Switch, Virtual Console), betas, demos, pirates, hacks: not here.
pub const RELEASES: &[Release] = &[
    r(0x9F7FDD53, Gen1, En, "Pokemon - Red Version (USA, Europe) (SGB Enhanced)"),
    r(0xD6DA8A1A, Gen1, En, "Pokemon - Blue Version (USA, Europe) (SGB Enhanced)"),
    r(0x7D527D62, Gen1, En, "Pokemon - Yellow Version - Special Pikachu Edition (USA, Europe) (CGB+SGB Enhanced)"),
    r(0x89197825, Gen1, De, "Pokemon - Rote Edition (Germany) (SGB Enhanced)"),
    r(0x9C336307, Gen1, De, "Pokemon - Blaue Edition (Germany) (SGB Enhanced)"),
    r(0x7A01E45A, Gen1, De, "Pokemon - Gelbe Edition - Special Pikachu Edition (Germany) (CGB+SGB Enhanced)"),
    r(0xD8507D8A, Gen1, Es, "Pokemon - Edicion Roja (Spain) (SGB Enhanced)"),
    r(0xD95416F9, Gen1, Es, "Pokemon - Edicion Azul (Spain) (SGB Enhanced)"),
    r(0x964B7A10, Gen1, Es, "Pokemon - Edicion Amarilla - Edicion Especial Pikachu (Spain) (CGB+SGB Enhanced)"),
    r(0x337FCE11, Gen1, Fr, "Pokemon - Version Rouge (France) (SGB Enhanced)"),
    r(0x50E2FC1D, Gen1, Fr, "Pokemon - Version Bleue (France) (SGB Enhanced)"),
    r(0xD03426E9, Gen1, Fr, "Pokemon - Version Jaune - Edition Speciale Pikachu (France) (CGB+SGB Enhanced)"),
    r(0x2945ACEB, Gen1, It, "Pokemon - Versione Rossa (Italy) (SGB Enhanced)"),
    r(0x4D0984A9, Gen1, It, "Pokemon - Versione Blu (Italy) (SGB Enhanced)"),
    r(0x8B56FE33, Gen1, It, "Pokemon - Versione Gialla - Speciale Edizione Pikachu (Italy) (CGB+SGB Enhanced)"),
    r(0x6BDE3C3E, GoldSilver, En, "Pokemon - Gold Version (USA, Europe) (SGB Enhanced) (GB Compatible)"),
    r(0x8AD48636, GoldSilver, En, "Pokemon - Silver Version (USA, Europe) (SGB Enhanced) (GB Compatible)"),
    r(0x4889DFAA, GoldSilver, De, "Pokemon - Goldene Edition (Germany) (SGB Enhanced) (GB Compatible)"),
    r(0x96C9DB95, GoldSilver, De, "Pokemon - Silberne Edition (Germany) (SGB Enhanced) (GB Compatible)"),
    r(0x3434A92B, GoldSilver, Es, "Pokemon - Edicion Oro (Spain) (SGB Enhanced) (GB Compatible)"),
    r(0x1D9FAAC5, GoldSilver, Es, "Pokemon - Edicion Plata (Spain) (SGB Enhanced) (GB Compatible)"),
    r(0x37A70702, GoldSilver, Fr, "Pokemon - Version Or (France) (SGB Enhanced) (GB Compatible)"),
    r(0xE0C216EA, GoldSilver, Fr, "Pokemon - Version Argent (France) (SGB Enhanced) (GB Compatible)"),
    r(0x4C184CE3, GoldSilver, It, "Pokemon - Versione Oro (Italy) (SGB Enhanced) (GB Compatible)"),
    r(0xCBA6D2D4, GoldSilver, It, "Pokemon - Versione Argento (Italy) (SGB Enhanced) (GB Compatible)"),
    r(0xEE6F5188, Crystal, En, "Pokemon - Crystal Version (USA)"),
    r(0x3358E30A, Crystal, En, "Pokemon - Crystal Version (USA, Europe) (Rev 1)"),
    r(0xBB6DD80C, Crystal, En, "Pokemon - Crystal Version (Australia)"),
    r(0x616D85DE, Crystal, De, "Pokemon - Kristall-Edition (Germany)"),
    r(0xFF0A6F8A, Crystal, Es, "Pokemon - Edicion Cristal (Spain)"),
    r(0x878B2AA7, Crystal, Fr, "Pokemon - Version Cristal (France)"),
    r(0xD45AC039, Crystal, It, "Pokemon - Versione Cristallo (Italy)"),
    r(0xF0815EE7, RubySapphire, En, "Pokemon - Ruby Version (USA, Europe)"),
    r(0x61641576, RubySapphire, En, "Pokemon - Ruby Version (USA, Europe) (Rev 1)"),
    r(0xAEAC73E6, RubySapphire, En, "Pokemon - Ruby Version (USA, Europe) (Rev 2)"),
    r(0x554DEDC4, RubySapphire, En, "Pokemon - Sapphire Version (USA, Europe)"),
    r(0xBAFEDAE5, RubySapphire, En, "Pokemon - Sapphire Version (USA, Europe) (Rev 1)"),
    r(0x9CC4410E, RubySapphire, En, "Pokemon - Sapphire Version (USA, Europe) (Rev 2)"),
    r(0x15E1E280, RubySapphire, De, "Pokemon - Rubin-Edition (Germany)"),
    r(0xCAE89464, RubySapphire, De, "Pokemon - Rubin-Edition (Germany) (Rev 1)"),
    r(0x6FCD7A98, RubySapphire, De, "Pokemon - Saphir-Edition (Germany)"),
    r(0xB0C40C7C, RubySapphire, De, "Pokemon - Saphir-Edition (Germany) (Rev 1)"),
    r(0xEB0729CF, RubySapphire, Es, "Pokemon - Edicion Rubi (Spain)"),
    r(0xB980FFF5, RubySapphire, Es, "Pokemon - Edicion Rubi (Spain) (Rev 1)"),
    r(0xA04F5F0B, RubySapphire, Es, "Pokemon - Edicion Zafiro (Spain)"),
    r(0xF2C88931, RubySapphire, Es, "Pokemon - Edicion Zafiro (Spain) (Rev 1)"),
    r(0x690FD310, RubySapphire, Fr, "Pokemon - Version Rubis (France)"),
    r(0x9F981F72, RubySapphire, Fr, "Pokemon - Version Rubis (France) (Rev 1)"),
    r(0x3581A05F, RubySapphire, Fr, "Pokemon - Version Saphir (France)"),
    r(0x2AE49146, RubySapphire, Fr, "Pokemon - Version Saphir (France) (Rev 1)"),
    r(0xC18231A9, RubySapphire, It, "Pokemon - Versione Rubino (Italy)"),
    r(0x9305E793, RubySapphire, It, "Pokemon - Versione Rubino (Italy) (Rev 1)"),
    r(0x0C7992A9, RubySapphire, It, "Pokemon - Versione Zaffiro (Italy)"),
    r(0x5EFE4493, RubySapphire, It, "Pokemon - Versione Zaffiro (Italy) (Rev 1)"),
    r(0x1F1C08FB, Emerald, En, "Pokemon - Emerald Version (USA, Europe)"),
    r(0x34C9DF89, Emerald, De, "Pokemon - Smaragd-Edition (Germany)"),
    r(0x8C4D3108, Emerald, Es, "Pokemon - Edicion Esmeralda (Spain)"),
    r(0xA3FDCCB1, Emerald, Fr, "Pokemon - Version Emeraude (France)"),
    r(0xA0AEC80A, Emerald, It, "Pokemon - Versione Smeraldo (Italy)"),
    r(0xDD88761C, FireRedLeafGreen, En, "Pokemon - FireRed Version (USA, Europe)"),
    r(0x84EE4776, FireRedLeafGreen, En, "Pokemon - FireRed Version (USA, Europe) (Rev 1)"),
    r(0xD69C96CC, FireRedLeafGreen, En, "Pokemon - LeafGreen Version (USA, Europe)"),
    r(0xDAFFECEC, FireRedLeafGreen, En, "Pokemon - LeafGreen Version (USA, Europe) (Rev 1)"),
    r(0x1A81EEDF, FireRedLeafGreen, De, "Pokemon - Feuerrote Edition (Germany)"),
    r(0xD12F1FDD, FireRedLeafGreen, De, "Pokemon - Blattgruene Edition (Germany)"),
    r(0x9F08064E, FireRedLeafGreen, Es, "Pokemon - Edicion Rojo Fuego (Spain)"),
    r(0x2CA11D59, FireRedLeafGreen, Es, "Pokemon - Edicion Verde Hoja (Spain)"),
    r(0x5DC668F6, FireRedLeafGreen, Fr, "Pokemon - Version Rouge Feu (France)"),
    r(0xBA3285E3, FireRedLeafGreen, Fr, "Pokemon - Version Vert Feuille (France)"),
    r(0x73A72167, FireRedLeafGreen, It, "Pokemon - Versione Rosso Fuoco (Italy)"),
    r(0x16974506, FireRedLeafGreen, It, "Pokemon - Versione Verde Foglia (Italy)"),
    r(0xD63ED5F8, SuperMetroid, En, "Super Metroid (Japan, USA) (En,Ja)"),
    r(0xAD2CBF9C, SuperMetroid, En, "Super Metroid (Europe) (En,Fr,De)"),
    r(0x5C61A844, ZeroMission, En, "Metroid - Zero Mission (USA, Australia)"),
    r(0xF1D92E63, ZeroMission, En, "Metroid - Zero Mission (Europe) (En,Fr,De,Es,It)"),
    r(0xB19ED489, MarioWorld, En, "Super Mario World (USA)"),
    r(0x3C41070F, MarioWorld, En, "Super Mario World (Europe)"),
    r(0xB47F5F20, MarioWorld, En, "Super Mario World (Europe) (Rev 1)"),
    r(0x0EC0DDAC, MarioWorld, En, "Super Mario World - Super Mario Bros. 4 (Japan)"),
    r(0xF84305B1, AllStarsWorld, En, "Super Mario All-Stars + Super Mario World (USA)"),
    // The same 2.5 MiB with zeros to 3 MiB, as older dumps have it.
    r(0x8089624C, AllStarsWorld, En, "Super Mario All-Stars + Super Mario World (USA) (padded to 3 MiB)"),
    r(0x3CE60709, Mario64, En, "Super Mario 64 (USA)"),
    r(0x42C43204, Mario64, En, "Super Mario 64 (USA) (byte-swapped)"),
    r(0x03048DE6, Mario64, En, "Super Mario 64 (Europe) (En,Fr,De)"),
    r(0x11FB579B, Mario64, En, "Super Mario 64 (Europe) (En,Fr,De) (byte-swapped)"),
    r(0xDD801954, Mario64, En, "Super Mario 64 (Japan)"),
    r(0x5CF7952A, Mario64, En, "Super Mario 64 (Japan) (byte-swapped)"),
    r(0xA1E15117, Mario64, En, "Super Mario 64 (Japan) (Rev 3) (Shindou Edition)"),
    r(0xBC9FF5F2, Mario64, En, "Super Mario 64 (Japan) (Rev 3) (Shindou Edition) (byte-swapped)"),
    r(0xCD16C529, Ocarina, En, "Legend of Zelda, The - Ocarina of Time (USA)"),
    r(0xEC95702D, Ocarina, En, "Legend of Zelda, The - Ocarina of Time (USA) (byte-swapped)"),
    r(0x3FD2151E, Ocarina, En, "Legend of Zelda, The - Ocarina of Time (USA) (Rev 1)"),
    r(0xAA07C8BA, Ocarina, En, "Legend of Zelda, The - Ocarina of Time (USA) (Rev 1) (byte-swapped)"),
    r(0x32120C23, Ocarina, En, "Legend of Zelda, The - Ocarina of Time (USA) (Rev 2)"),
    r(0x3C7DBF5B, Ocarina, En, "Legend of Zelda, The - Ocarina of Time (USA) (Rev 2) (byte-swapped)"),
    r(0x946FD0F7, Ocarina, En, "Legend of Zelda, The - Ocarina of Time (Europe) (En,Fr,De)"),
    r(0x9852A62F, Ocarina, En, "Legend of Zelda, The - Ocarina of Time (Europe) (En,Fr,De) (byte-swapped)"),
    r(0xA108F6E3, Ocarina, En, "Legend of Zelda, The - Ocarina of Time (Europe) (En,Fr,De) (Rev 1)"),
    r(0xAB0FFBAE, Ocarina, En, "Legend of Zelda, The - Ocarina of Time (Europe) (En,Fr,De) (Rev 1) (byte-swapped)"),
    r(0xB428D8A7, MajorasMask, En, "Legend of Zelda, The - Majora's Mask (USA)"),
    r(0x3EE3F2D1, MajorasMask, En, "Legend of Zelda, The - Majora's Mask (USA) (byte-swapped)"),
    r(0x434389C1, MarioKart64, En, "Mario Kart 64 (USA)"),
    r(0x2BCEE11C, MarioKart64, En, "Mario Kart 64 (USA) (byte-swapped)"),
    r(0xFAA6B083, MarioKart64, En, "Mario Kart 64 (Europe)"),
    r(0x6787E212, MarioKart64, En, "Mario Kart 64 (Europe) (byte-swapped)"),
    r(0x0248F6C3, MarioKart64, En, "Mario Kart 64 (Europe) (Rev 1)"),
    r(0x032625B0, MarioKart64, En, "Mario Kart 64 (Europe) (Rev 1) (byte-swapped)"),
    r(0x5D9696DF, MarioKart64, En, "Mario Kart 64 (Japan)"),
    r(0x4711A9DC, MarioKart64, En, "Mario Kart 64 (Japan) (byte-swapped)"),
    r(0x6CED6472, MarioKart64, En, "Mario Kart 64 (Japan) (Rev 1)"),
    r(0x26450AAB, MarioKart64, En, "Mario Kart 64 (Japan) (Rev 1) (byte-swapped)"),
    r(0xB1FCAA9C, StarFox64, En, "Star Fox 64 (USA)"),
    r(0x363E7EE8, StarFox64, En, "Star Fox 64 (USA) (byte-swapped)"),
    r(0xB1B5FC46, StarFox64, En, "Star Fox 64 (USA) (Rev 1)"),
    r(0xD71902B0, StarFox64, En, "Star Fox 64 (USA) (Rev 1) (byte-swapped)"),
    r(0x411142A7, StarFox64, En, "Star Fox 64 (Japan)"),
    r(0x879EDB89, StarFox64, En, "Star Fox 64 (Japan) (byte-swapped)"),
    r(0x9A3425DA, StarFox64, En, "Lylat Wars (Australia) (En,Fr,De)"),
    r(0xED1249A5, StarFox64, En, "Lylat Wars (Australia) (En,Fr,De) (byte-swapped)"),
    r(0xEB759206, DiddyKongRacing, En, "Diddy Kong Racing (USA) (En,Fr)"),
    r(0x9D2935A1, DiddyKongRacing, En, "Diddy Kong Racing (USA) (En,Fr) (byte-swapped)"),
    r(0x5ACCA298, DiddyKongRacing, En, "Diddy Kong Racing (USA) (En,Fr) (Rev 1)"),
    r(0x96C32BB6, DiddyKongRacing, En, "Diddy Kong Racing (USA) (En,Fr) (Rev 1) (byte-swapped)"),
    r(0x4A13323C, DiddyKongRacing, En, "Diddy Kong Racing (Europe) (En,Fr,De)"),
    r(0x883DF1EA, DiddyKongRacing, En, "Diddy Kong Racing (Europe) (En,Fr,De) (byte-swapped)"),
    r(0xB1E87639, DiddyKongRacing, En, "Diddy Kong Racing (Europe) (En,Fr,De) (Rev 1)"),
    r(0xF05D414F, DiddyKongRacing, En, "Diddy Kong Racing (Europe) (En,Fr,De) (Rev 1) (byte-swapped)"),
    r(0xB566FB94, DiddyKongRacing, En, "Diddy Kong Racing (Japan)"),
    r(0x95931356, DiddyKongRacing, En, "Diddy Kong Racing (Japan) (byte-swapped)"),
    r(0xB6330846, GoldenEye, En, "GoldenEye 007 (USA)"),
    r(0x8B70CB5B, GoldenEye, En, "GoldenEye 007 (USA) (byte-swapped)"),
    r(0x9EC14AEB, GoldenEye, En, "GoldenEye 007 (Europe)"),
    r(0x7425AE2D, GoldenEye, En, "GoldenEye 007 (Europe) (byte-swapped)"),
    r(0xAD429961, BanjoKazooie, En, "Banjo-Kazooie (USA)"),
    r(0x4FD43199, BanjoKazooie, En, "Banjo-Kazooie (USA) (byte-swapped)"),
    r(0xFB7FFB10, BanjoKazooie, En, "Banjo-Kazooie (USA) (Rev 1)"),
    r(0x90B38651, BanjoKazooie, En, "Banjo-Kazooie (USA) (Rev 1) (byte-swapped)"),
    r(0x525899C9, BanjoKazooie, En, "Banjo-Kazooie (Europe) (En,Fr,De)"),
    r(0x4AF7C16B, BanjoKazooie, En, "Banjo-Kazooie (Europe) (En,Fr,De) (byte-swapped)"),
    r(0xA7F5CD7E, PaperMario, En, "Paper Mario (USA)"),
    r(0xD56D1C89, PaperMario, En, "Paper Mario (USA) (byte-swapped)"),
    r(0x9FC00CE3, PaperMario, En, "Paper Mario (Europe) (En,Fr,De,Es)"),
    r(0x406CE874, PaperMario, En, "Paper Mario (Europe) (En,Fr,De,Es) (byte-swapped)"),
    r(0xDC9BB451, EarthBound, En, "EarthBound (USA)"),
    r(0xA27F1C7A, FinalFantasy6, En, "Final Fantasy III (USA)"),
    r(0xC0FA0464, FinalFantasy6, En, "Final Fantasy III (USA) (Rev 1)"),
    r(0x97822948, LinksAwakening, En, "Legend of Zelda, The - Link's Awakening DX (USA, Europe) (SGB Enhanced) (GB Compatible)"),
    r(0xB38EB9DE, LinksAwakening, En, "Legend of Zelda, The - Link's Awakening DX (USA, Europe) (Rev 1) (SGB Enhanced) (GB Compatible)"),
    r(0x06887A34, LinksAwakening, En, "Legend of Zelda, The - Link's Awakening DX (USA, Europe) (Rev 2) (SGB Enhanced) (GB Compatible)"),
    r(0xFED5959B, LinksAwakening, En, "Legend of Zelda, The - Link's Awakening DX (Germany) (SGB Enhanced) (GB Compatible)"),
    r(0xEFB76777, LinksAwakening, En, "Legend of Zelda, The - Link's Awakening DX (Germany) (Rev 1) (SGB Enhanced) (GB Compatible)"),
    r(0xF48824FE, LinksAwakening, En, "Legend of Zelda, The - Link's Awakening DX (France) (SGB Enhanced) (GB Compatible)"),
    r(0x4E2B75E7, LinksAwakening, En, "Legend of Zelda, The - Link's Awakening DX (France) (Rev 1) (SGB Enhanced) (GB Compatible)"),
    r(0x3800A387, OracleOfAges, En, "Legend of Zelda, The - Oracle of Ages (USA, Australia)"),
    r(0xD7E9F5D7, OracleOfSeasons, En, "Legend of Zelda, The - Oracle of Seasons (USA, Australia)"),
    r(0xABCEBBB1, MinishCap, En, "Legend of Zelda, The - The Minish Cap (USA)"),
    r(0xE8637292, MinishCap, En, "Legend of Zelda, The - The Minish Cap (Europe) (En,Fr,De,Es,It)"),
    r(0xC946DCA0, DonkeyKong1, En, "Donkey Kong Country (USA)"),
    r(0x3EAA5697, DonkeyKong1, En, "Donkey Kong Country (USA) (Rev 1)"),
    r(0x006364DB, DonkeyKong2, En, "Donkey Kong Country 2 - Diddy's Kong Quest (USA) (En,Fr)"),
    r(0x4E2D90F4, DonkeyKong2, En, "Donkey Kong Country 2 - Diddy's Kong Quest (USA) (En,Fr) (Rev 1)"),
    r(0x448EEC19, DonkeyKong3, En, "Donkey Kong Country 3 - Dixie Kong's Double Trouble! (USA) (En,Fr)"),
    r(0x2D206BF7, ChronoTrigger, En, "Chrono Trigger (USA)"),
    r(0xE1FB68E8, GoldenSun, En, "Golden Sun (USA, Europe)"),
    r(0x1053DCE4, GoldenSun, De, "Golden Sun (Germany)"),
    r(0xF6521161, GoldenSun, Fr, "Golden Sun (France)"),
    r(0xC63008D6, GoldenSun, Es, "Golden Sun (Spain)"),
    r(0xF3128812, GoldenSun, It, "Golden Sun (Italy)"),
    r(0x606A1C4D, GoldenSunLostAge, En, "Golden Sun - The Lost Age (USA, Europe)"),
    r(0xD981D889, GoldenSunLostAge, De, "Golden Sun - Die Vergessene Epoche (Germany)"),
    r(0x1090BD33, GoldenSunLostAge, Fr, "Golden Sun - L'Age Perdu (France)"),
    r(0xEE38BA94, GoldenSunLostAge, Es, "Golden Sun - La Edad Perdida (Spain)"),
    r(0xA3E49743, GoldenSunLostAge, It, "Golden Sun - L'Era Perduta (Italy)"),
    r(0x9F2A3048, KirbyMirror, En, "Kirby & The Amazing Mirror (USA)"),
    r(0x1B8A0625, MarioRpg, En, "Super Mario RPG - Legend of the Seven Stars (USA)"),
    r(0x20F2AC29, Lufia2, En, "Lufia II - Rise of the Sinistrals (USA)"),
    r(0xDD0AC86C, MysteryDungeonRed, En, "Pokemon Mystery Dungeon - Red Rescue Team (USA, Australia)"),
    r(0xD708F5AB, FinalFantasy6Advance, En, "Final Fantasy VI Advance (USA)"),
    r(0x6649D2CE, TacticsOgre, En, "Tactics Ogre - The Knight of Lodis (USA)"),
    r(0x67CDACC5, BreathOfFire2, En, "Breath of Fire II (USA)"),
    r(0xE718D850, SuperstarSaga, En, "Mario & Luigi - Superstar Saga (USA)"),
    // The fan translation's v1.3a with the HQ sound patch (the save code is the Japanese game's, byte for byte); the
    // Japanese ROM itself writes its names in its own letters, so it isn't listed.
    r(0x789605CD, Mother3, En, "Mother 3 (Japan) [T-En v1.3a, HQ Sound]"),
    r(0x6C75479C, MetroidFusion, En, "Metroid Fusion (USA)"),
    r(0x974E46AB, MetroidFusion, En, "Metroid Fusion (Europe) (En,Fr,De,Es,It)"),
    r(0x2A524221, FireEmblem7, En, "Fire Emblem (USA, Australia)"),
    r(0xA47246AE, FireEmblem8, En, "Fire Emblem - The Sacred Stones (USA, Australia)"),
    r(0x777AAC2F, LinkToThePast, En, "Legend of Zelda, The - A Link to the Past (USA)"),
    r(0x04D55E12, LinkToThePast, En, "Legend of Zelda, The - A Link to the Past (Europe)"),
    r(0x6A6C2091, LinkToThePast, De, "Legend of Zelda, The - A Link to the Past (Germany)"),
    r(0x1F8C30E8, LinkToThePast, Fr, "Legend of Zelda, The - A Link to the Past (France)"),
    r(0x47760381, LinkToThePast, Fr, "Legend of Zelda, The - A Link to the Past (Canada) (Fr)"),
    // The DS games by their game code (`ds_key`); one code covers USA and Europe and every revision.
    ds(b"ADAE", DiamondPearl, En, "Pokemon - Diamond Version (USA) / (Europe)"),
    ds(b"APAE", DiamondPearl, En, "Pokemon - Pearl Version (USA) / (Europe)"),
    ds(b"ADAD", DiamondPearl, De, "Pokemon - Diamant-Edition (Germany)"),
    ds(b"APAD", DiamondPearl, De, "Pokemon - Perl-Edition (Germany)"),
    ds(b"ADAS", DiamondPearl, Es, "Pokemon - Edicion Diamante (Spain)"),
    ds(b"APAS", DiamondPearl, Es, "Pokemon - Edicion Perla (Spain)"),
    ds(b"ADAF", DiamondPearl, Fr, "Pokemon - Version Diamant (France)"),
    ds(b"APAF", DiamondPearl, Fr, "Pokemon - Version Perle (France)"),
    ds(b"ADAI", DiamondPearl, It, "Pokemon - Versione Diamante (Italy)"),
    ds(b"APAI", DiamondPearl, It, "Pokemon - Versione Perla (Italy)"),
    ds(b"CPUE", Platinum, En, "Pokemon - Platinum Version (USA) / (Europe)"),
    ds(b"CPUD", Platinum, De, "Pokemon - Platin-Edition (Germany)"),
    ds(b"CPUS", Platinum, Es, "Pokemon - Edicion Platino (Spain)"),
    ds(b"CPUF", Platinum, Fr, "Pokemon - Version Platine (France)"),
    ds(b"CPUI", Platinum, It, "Pokemon - Versione Platino (Italy)"),
    ds(b"IPKE", HeartGoldSoulSilver, En, "Pokemon - HeartGold Version (USA) / (Europe)"),
    ds(b"IPGE", HeartGoldSoulSilver, En, "Pokemon - SoulSilver Version (USA, Australia) / (Europe)"),
    ds(b"IPKD", HeartGoldSoulSilver, De, "Pokemon - Goldene Edition HeartGold (Germany)"),
    ds(b"IPGD", HeartGoldSoulSilver, De, "Pokemon - Silberne Edition SoulSilver (Germany)"),
    ds(b"IPKS", HeartGoldSoulSilver, Es, "Pokemon - Edicion Oro HeartGold (Spain)"),
    ds(b"IPGS", HeartGoldSoulSilver, Es, "Pokemon - Edicion Plata SoulSilver (Spain)"),
    ds(b"IPKF", HeartGoldSoulSilver, Fr, "Pokemon - Version Or HeartGold (France)"),
    ds(b"IPGF", HeartGoldSoulSilver, Fr, "Pokemon - Version Argent SoulSilver (France)"),
    ds(b"IPKI", HeartGoldSoulSilver, It, "Pokemon - Versione Oro HeartGold (Italy)"),
    ds(b"IPGI", HeartGoldSoulSilver, It, "Pokemon - Versione Argento SoulSilver (Italy)"),
    ds(b"IRBO", BlackWhite, En, "Pokemon - Black Version (USA, Europe)"),
    ds(b"IRAO", BlackWhite, En, "Pokemon - White Version (USA, Europe)"),
    ds(b"IRBD", BlackWhite, De, "Pokemon - Schwarze Edition (Germany)"),
    ds(b"IRAD", BlackWhite, De, "Pokemon - Weisse Edition (Germany)"),
    ds(b"IRBS", BlackWhite, Es, "Pokemon - Edicion Negra (Spain)"),
    ds(b"IRAS", BlackWhite, Es, "Pokemon - Edicion Blanca (Spain)"),
    ds(b"IRBF", BlackWhite, Fr, "Pokemon - Version Noire (France)"),
    ds(b"IRAF", BlackWhite, Fr, "Pokemon - Version Blanche (France)"),
    ds(b"IRBI", BlackWhite, It, "Pokemon - Versione Nera (Italy)"),
    ds(b"IRAI", BlackWhite, It, "Pokemon - Versione Bianca (Italy)"),
    ds(b"IREO", BlackWhite2, En, "Pokemon - Black Version 2 (USA, Europe)"),
    ds(b"IRDO", BlackWhite2, En, "Pokemon - White Version 2 (USA, Europe)"),
    ds(b"IRED", BlackWhite2, De, "Pokemon - Schwarze Edition 2 (Germany)"),
    ds(b"IRDD", BlackWhite2, De, "Pokemon - Weisse Edition 2 (Germany)"),
    ds(b"IRES", BlackWhite2, Es, "Pokemon - Edicion Negra 2 (Spain)"),
    ds(b"IRDS", BlackWhite2, Es, "Pokemon - Edicion Blanca 2 (Spain)"),
    ds(b"IREF", BlackWhite2, Fr, "Pokemon - Version Noire 2 (France)"),
    ds(b"IRDF", BlackWhite2, Fr, "Pokemon - Version Blanche 2 (France)"),
    ds(b"IREI", BlackWhite2, It, "Pokemon - Versione Nera 2 (Italy)"),
    ds(b"IRDI", BlackWhite2, It, "Pokemon - Versione Bianca 2 (Italy)"),
    // PlayStation 1 discs by their disc serial (`ps1_key`); never CRC-32 hashed.
    ds(b"FF7U", FinalFantasy7, En, "Final Fantasy VII (USA)"),
    ds(b"FF7E", FinalFantasy7, En, "Final Fantasy VII (Europe)"),
    ds(b"STNU", SymphonyOfTheNight, En, "Castlevania - Symphony of the Night (USA)"),
    ds(b"STNE", SymphonyOfTheNight, En, "Castlevania - Symphony of the Night (Europe)"),
    ds(b"FF8U", FinalFantasy8, En, "Final Fantasy VIII (USA)"),
    ds(b"FF8E", FinalFantasy8, En, "Final Fantasy VIII (Europe, Australia)"),
    ds(b"FF8F", FinalFantasy8, Fr, "Final Fantasy VIII (France)"),
    ds(b"FF8D", FinalFantasy8, De, "Final Fantasy VIII (Germany)"),
    ds(b"FF8I", FinalFantasy8, It, "Final Fantasy VIII (Italy)"),
    ds(b"FF8S", FinalFantasy8, Es, "Final Fantasy VIII (Spain)"),
    ds(b"FF9U", FinalFantasy9, En, "Final Fantasy IX (USA)"),
    ds(b"FF9E", FinalFantasy9, En, "Final Fantasy IX (Europe)"),
    ds(b"FF9F", FinalFantasy9, Fr, "Final Fantasy IX (France)"),
    ds(b"FF9D", FinalFantasy9, De, "Final Fantasy IX (Germany)"),
    ds(b"FF9I", FinalFantasy9, It, "Final Fantasy IX (Italy)"),
    ds(b"FF9S", FinalFantasy9, Es, "Final Fantasy IX (Spain)"),
    ds(b"FFTU", FinalFantasyTactics, En, "Final Fantasy Tactics (USA)"),
    ds(b"CB2U", CrashBandicoot2, En, "Crash Bandicoot 2 - Cortex Strikes Back (USA)"),
    ds(b"CB2E", CrashBandicoot2, En, "Crash Bandicoot 2 - Cortex Strikes Back (Europe) (En,Fr,De,Es,It)"),
    ds(b"SP1U", Spyro1, En, "Spyro the Dragon (USA)"),
    ds(b"SP1E", Spyro1, En, "Spyro the Dragon (Europe) (En,Fr,De,Es,It)"),
    ds(b"MGSU", MetalGearSolid, En, "Metal Gear Solid (USA)"),
    ds(b"MGSE", MetalGearSolid, En, "Metal Gear Solid (Europe)"),
    ds(b"MGSF", MetalGearSolid, Fr, "Metal Gear Solid (France)"),
    ds(b"MGSD", MetalGearSolid, De, "Metal Gear Solid (Germany)"),
    ds(b"MGSI", MetalGearSolid, It, "Metal Gear Solid (Italy)"),
    ds(b"MGSS", MetalGearSolid, Es, "Metal Gear Solid (Spain)"),
    ds(b"RE2U", ResidentEvil2, En, "Resident Evil 2 (USA)"),
    ds(b"RE2D", ResidentEvil2, En, "Resident Evil 2 (USA) (DualShock Ver.)"),
    ds(b"RE2E", ResidentEvil2, En, "Resident Evil 2 (Europe)"),
    ds(b"RE2F", ResidentEvil2, Fr, "Resident Evil 2 (France)"),
    ds(b"RE2G", ResidentEvil2, De, "Resident Evil 2 (Germany)"),
    ds(b"RE2I", ResidentEvil2, It, "Resident Evil 2 (Italy)"),
    ds(b"RE2S", ResidentEvil2, Es, "Resident Evil 2 (Spain)"),
    // Mega Drive, GBA, SNES, NES and GB classics.
    r(0x63522553, Sonic3Knuckles, En, "Sonic & Knuckles + Sonic The Hedgehog 3 (USA) (Lock-On)"),
    r(0x92F0929E, Sonic3Knuckles, En, "Sonic & Knuckles + Sonic 3 (Europe) (Lock-On)"),
    r(0x0C06AA82, Sonic3Knuckles, En, "Sonic & Knuckles + Sonic The Hedgehog 3 (Japan, Korea) (En) (Lock-On)"),
    r(0x35536183, AriaOfSorrow, En, "Castlevania - Aria of Sorrow (USA)"),
    r(0xD0C91F74, AriaOfSorrow, En, "Castlevania - Aria of Sorrow (Europe) (En,Fr,De)"),
    r(0xD138F224, YoshisIsland, En, "Super Mario World 2 - Yoshi's Island (USA)"),
    r(0xCF98DDAA, YoshisIsland, En, "Super Mario World 2 - Yoshi's Island (USA) (Rev 1)"),
    r(0x857980B2, YoshisIsland, En, "Super Mario World 2 - Yoshi's Island (Europe) (En,Fr,De)"),
    r(0x07E01EF9, YoshisIsland, En, "Super Mario World 2 - Yoshi's Island (Europe) (En,Fr,De) (Rev 1)"),
    r(0xE71B3E72, YoshisIsland, En, "Super Mario World 2 - Yoshi's Island (Europe) (En,Fr,De) (Rev 2)"),
    r(0xD0176B24, SecretOfMana, En, "Secret of Mana (USA)"),
    r(0xC5CB2F26, SecretOfMana, En, "Secret of Mana (Europe)"),
    r(0xDE112322, SecretOfMana, En, "Secret of Mana (Europe) (Rev 1)"),
    r(0xB069BB3A, SecretOfMana, De, "Secret of Mana (Germany)"),
    r(0x6BE4CA95, SecretOfMana, Fr, "Secret of Mana (France)"),
    r(0xE9334B9E, SecretOfMana, Fr, "Secret of Mana (France) (Rev 1)"),
    // NES Legend of Zelda: both headerless No-Intro CRCs and 16-byte iNES CRCs (for zipped archives).
    r(0x3FE272FB, Zelda1, En, "Legend of Zelda, The (USA)"),
    r(0x316CFF69, Zelda1, En, "Legend of Zelda, The (USA) (iNES)"),
    r(0xEAF7ED72, Zelda1, En, "Legend of Zelda, The (USA) (Rev 1)"),
    r(0xE47960E0, Zelda1, En, "Legend of Zelda, The (USA) (Rev 1) (iNES)"),
    r(0xED7F5555, Zelda1, En, "Legend of Zelda, The (Europe)"),
    r(0xA372D798, Zelda1, En, "Legend of Zelda, The (Europe) (iNES)"),
    r(0xD44B412E, Zelda1, En, "Legend of Zelda, The (Europe) (Rev 1)"),
    r(0x9A46C3E3, Zelda1, En, "Legend of Zelda, The (Europe) (Rev 1) (iNES)"),
    r(0xD5EC24E4, MarioLand2, En, "Super Mario Land 2 - 6 Golden Coins (USA, Europe)"),
    r(0xE6F886E5, MarioLand2, En, "Super Mario Land 2 - 6 Golden Coins (USA, Europe) (Rev 1)"),
    r(0x635A9112, MarioLand2, En, "Super Mario Land 2 - 6 Golden Coins (USA, Europe) (Rev 2)"),
    r(0xDBEF116C, AdvanceWars, En, "Advance Wars (USA)"),
    r(0x26FD0FC9, AdvanceWars, En, "Advance Wars (USA) (Rev 1)"),
    r(0x66FB29E9, AdvanceWars, En, "Advance Wars (Europe) (En,Fr,De,Es)"),
    // Dark until a save each release wrote has confirmed it, one by one ([`CHECKED_KEYS`]).
    ds(b"C2SE", ExplorersOfSky, En, "Pokemon Mystery Dungeon - Explorers of Sky (USA)"),
    ds(b"C2SP", ExplorersOfSky, En, "Pokemon Mystery Dungeon - Explorers of Sky (Europe) (En,Fr,De,Es,It)"),
    ds(b"APHE", MysteryDungeonBlue, En, "Pokemon Mystery Dungeon - Blue Rescue Team (USA, Australia)"),
    ds(b"ASCE", SonicRush, En, "Sonic Rush (USA) (En,Ja,Fr,De,Es,It)"),
    ds(b"ASCP", SonicRush, En, "Sonic Rush (Europe) (En,Ja,Fr,De,Es,It)"),
    r(0x63F70FD8, SonicAdvance, En, "Sonic Advance (USA) (En,Ja)"),
    r(0x6232839B, SonicAdvance, En, "Sonic Advance (Europe) (En,Ja,Fr,De,Es)"),
    r(0x7EFEE7F7, SonicAdvance2, En, "Sonic Advance 2 (USA) (En,Ja,Fr,De,Es,It)"),
    r(0x89509891, SonicAdvance2, En, "Sonic Advance 2 (Europe) (En,Ja,Fr,De,Es,It)"),
    r(0x49DDA5E6, SonicAdvance3, En, "Sonic Advance 3 (USA) (En,Ja,Fr,De,Es,It)"),
    r(0x5BF83456, SonicAdvance3, En, "Sonic Advance 3 (Europe) (En,Ja,Fr,De,Es,It)"),
    r(0xD6141609, WarioLand4, En, "Wario Land 4 (USA, Europe)"),
    r(0xD031CE67, ChainOfMemories, En, "Kingdom Hearts - Chain of Memories (USA)"),
    r(KINGDOM_HEARTS_EUROPE, ChainOfMemories, En, "Kingdom Hearts - Chain of Memories (Europe) (En,Fr,De,Es,It)"),
    r(0x1CC059A4, CircleOfTheMoon, En, "Castlevania - Circle of the Moon (USA)"),
    r(0x611535DC, CircleOfTheMoon, En, "Castlevania (Europe)"),
    r(0xB992A3C0, PinballRubySapphire, En, "Pokemon Pinball - Ruby & Sapphire (USA)"),
    // More PlayStation 1 classics, all of them dark so far. Europe's Crash Bandicoot reads as nothing even so: how its
    // save's title is written is not confirmed (`case_knows_ps1::read_crash1`).
    ds(b"CB1U", CrashBandicoot, En, "Crash Bandicoot (USA)"),
    ds(b"CB1E", CrashBandicoot, En, "Crash Bandicoot (Europe)"),
    ds(b"CTRU", CrashTeamRacing, En, "CTR - Crash Team Racing (USA)"),
    ds(b"CTRE", CrashTeamRacing, En, "CTR - Crash Team Racing (Europe)"),
    ds(b"SH1U", SilentHill, En, "Silent Hill (USA)"),
    ds(b"SH1E", SilentHill, En, "Silent Hill (Europe)"),
    ds(b"CCRU", ChronoCross, En, "Chrono Cross (USA)"),
    ds(b"TR2U", TombRaider2, En, "Tomb Raider II (USA)"),
    ds(b"TR2E", TombRaider2, En, "Tomb Raider II (Europe)"),
    // More N64, SNES, NES, Game Boy and Mega Drive classics, all of them dark so far. The N64's as a .z64 and, as an archive
    // states it, a .v64; the NES's without and with the iNES header. Super Smash Bros. of Europe and Australia reads as
    // nothing even so (`case_knows_retro::smash_bros_64`).
    r(0xBAB803EF, BanjoTooie, En, "Banjo-Tooie (USA)"),
    r(0x0E0DC5A5, BanjoTooie, En, "Banjo-Tooie (USA) (byte-swapped)"),
    r(0x1EC12F5A, BanjoTooie, En, "Banjo-Tooie (Europe) (En,Fr,De,Es)"),
    r(0x5EE620FB, BanjoTooie, En, "Banjo-Tooie (Europe) (En,Fr,De,Es) (byte-swapped)"),
    r(0x2736266A, BanjoTooie, En, "Banjo-Tooie (Australia)"),
    r(0x38EC4A6E, BanjoTooie, En, "Banjo-Tooie (Australia) (byte-swapped)"),
    r(0xD44B4FC6, DonkeyKong64, En, "Donkey Kong 64 (USA)"),
    r(0x96972D67, DonkeyKong64, En, "Donkey Kong 64 (USA) (byte-swapped)"),
    r(0xA28C71C6, DonkeyKong64, En, "Donkey Kong 64 (Europe) (En,Fr,De,Es)"),
    r(0xFC37B06A, DonkeyKong64, En, "Donkey Kong 64 (Europe) (En,Fr,De,Es) (byte-swapped)"),
    r(0x0B561FBA, FZeroX, En, "F-Zero X (USA)"),
    r(0x9408C2C1, FZeroX, En, "F-Zero X (USA) (byte-swapped)"),
    r(0x2D6F7E8B, FZeroX, En, "F-Zero X (Europe)"),
    r(0x3D95DF80, FZeroX, En, "F-Zero X (Europe) (byte-swapped)"),
    r(0xEB97929E, SmashBros64, En, "Super Smash Bros. (USA)"),
    r(0xDD2DF6D9, SmashBros64, En, "Super Smash Bros. (USA) (byte-swapped)"),
    r(0x45A91CB1, SmashBros64, En, "Super Smash Bros. (Europe) (En,Fr,De)"),
    r(0x7976248C, SmashBros64, En, "Super Smash Bros. (Europe) (En,Fr,De) (byte-swapped)"),
    r(0xE96779FA, SmashBros64, En, "Super Smash Bros. (Australia)"),
    r(0xB2F04090, SmashBros64, En, "Super Smash Bros. (Australia) (byte-swapped)"),
    r(0x4D60ABE5, MarioParty, En, "Mario Party (USA)"),
    r(0x4717CD1B, MarioParty, En, "Mario Party (USA) (byte-swapped)"),
    r(0xDA98A5D3, MarioParty, En, "Mario Party (Europe) (En,Fr,De)"),
    r(0x6973373F, MarioParty, En, "Mario Party (Europe) (En,Fr,De) (byte-swapped)"),
    r(0xCD80DB86, SuperMarioKart, En, "Super Mario Kart (USA)"),
    r(0x56410E5E, SuperMarioKart, En, "Super Mario Kart (Europe)"),
    r(0xE2F92F84, SuperPunchOut, En, "Super Punch-Out!! (USA)"),
    r(0xC6906F5F, SuperPunchOut, En, "Super Punch-Out!! (Europe)"),
    r(0xEAC3358D, ActRaiser, En, "ActRaiser (USA)"),
    r(0x09097B2B, ActRaiser, En, "ActRaiser (Europe)"),
    r(0xA27E2664, ActRaiser, Fr, "ActRaiser (France)"),
    r(0x29A78AF9, ActRaiser, De, "ActRaiser (Germany)"),
    r(0xCEBD2A31, FinalFantasy1, En, "Final Fantasy (USA)"),
    r(0x8125B019, FinalFantasy1, En, "Final Fantasy (USA) (iNES)"),
    r(0xD7794AFC, KirbysAdventure, En, "Kirby's Adventure (USA)"),
    r(0x4F20B058, KirbysAdventure, En, "Kirby's Adventure (USA) (iNES)"),
    r(0x5ED6F221, KirbysAdventure, En, "Kirby's Adventure (USA) (Rev 1)"),
    r(0xC68F0885, KirbysAdventure, En, "Kirby's Adventure (USA) (Rev 1) (iNES)"),
    r(0x2C088DC5, KirbysAdventure, En, "Kirby's Adventure (Europe)"),
    r(0xE0B3A241, KirbysAdventure, En, "Kirby's Adventure (Europe) (iNES)"),
    r(0x40BE3889, WarioLand1, En, "Wario Land - Super Mario Land 3 (World)"),
    r(0x9C54358D, WarioLand2, En, "Wario Land II (USA, Europe) (SGB Enhanced)"),
    r(0x480D0259, WarioLand3, En, "Wario Land 3 (World) (En,Ja)"),
    r(0x81069D53, PokemonTradingCardGame, En, "Pokemon Trading Card Game (USA, Australia) (SGB Enhanced) (GB Compatible)"),
    r(0x4523376E, PokemonTradingCardGame, En, "Pokemon Trading Card Game (Europe) (En,Fr,De) (SGB Enhanced) (GB Compatible)"),
    r(0xE82ACDFC, ShiningForce, En, "Shining Force (USA)"),
    r(0xB7278199, ShiningForce, En, "Shining Force (Europe)"),
];

/// Europe's Chain of Memories, whose saves carry another version than the USA's.
const KINGDOM_HEARTS_EUROPE: u32 = 0x772D_97FB;

/// The release a ROM's CRC-32 is (either of a file's two sums: as it is, or without its copier header), or None.
pub fn release(crc: u32, alt: Option<u32>) -> Option<&'static Release> {
    RELEASES.iter().find(|r| r.crc == crc || Some(r.crc) == alt)
}

/// Whether a ROM of `len` bytes in `system`'s folder could be one of [`RELEASES`] at all, so that only those are read
/// through for their checksum (a zip states its own; it is always worth asking).
pub fn worth_checking(system: &str, len: u64, zip: bool) -> bool {
    const KB: u64 = 1 << 10;
    const MB: u64 = 1 << 20;
    let stripped = if len % 1024 == 512 {
        len - 512
    } else if len % 1024 == 16 {
        len - 16
    } else {
        len
    };
    match system {
        "gb" | "gbc" | "gbh" | "gbch" => zip || stripped == MB / 2 || stripped == MB || stripped == 2 * MB,
        "gba" | "gbah" => zip || stripped == 4 * MB || stripped == 8 * MB || stripped == 16 * MB || stripped == 32 * MB,
        "snes" | "sfc" | "snesh" => zip || stripped == MB / 2 || stripped == MB || stripped == 2 * MB || stripped == 5 * MB / 2 || stripped == 3 * MB || stripped == 4 * MB,
        "n64" => zip || stripped == 8 * MB || stripped == 12 * MB || stripped == 16 * MB || stripped == 32 * MB || stripped == 40 * MB || stripped == 48 * MB,
        "nes" | "famicom" | "nesh" => zip || stripped == 128 * KB || stripped == 256 * KB || stripped == 768 * KB,
        "megadrive" | "genesis" | "md" | "megadrive-japan" | "genh" | "megadriveh" => zip || stripped == 2 * MB || stripped == 4 * MB,
        _ => false,
    }
}

/// Where the player is, as the save says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Progress {
    /// Badges (Gold, Silver and Crystal count Kanto's too), the first Pokémon of the team that isn't an egg (its
    /// name as the game shows it, its level; None when it can't be read or there is none yet), the game's clock.
    Pokemon { badges: u8, lead: Option<(String, u8)>, hours: u16, minutes: u8, art: TeamArt },
    /// Super Metroid and Metroid: Zero Mission: the item percentage the ending shows, and the game's clock.
    Items { percent: u8, hours: u16, minutes: u8 },
    /// Super Mario World: the exits the file select counts, of 96.
    Exits { done: u8, of: u8 },
    /// Super Mario 64: the stars the file select counts, of 120.
    Stars { done: u8, of: u8 },
    /// Mario Kart 64: the gold cups of the Grand Prix (4 cups in 4 classes).
    GoldCups { done: u8, of: u8 },
    /// Star Fox 64: the planets' medals won, and in Expert mode.
    Medals { normal: u8, expert: u8 },
    /// Diddy Kong Racing: the golden balloons (of 47).
    Balloons { done: u8, of: u8 },
    /// Ocarina of Time: the spiritual stones (of 3) until the first medallion, then the medallions (of 6), and the heart
    /// containers.
    Spirit { stones: u8, medallions: u8, hearts: u8 },
    /// Paper Mario: the Star Spirits rescued (of 7), Mario's level and the game's clock, as its file select shows them.
    StarSpirits { rescued: u8, level: u8, hours: u16, minutes: u8 },
    /// A role-playing game: the leader of the party (name as the game writes it, level; None when its name can't be
    /// read) and the game's clock.
    Hero { lead: Option<(String, u8)>, hours: u16, minutes: u8 },
    /// A role-playing game that keeps no clock to show: the party's leader and how many friends travel along.
    Party { lead: (String, u8), friends: u8 },
    /// A Link to the Past: the pendants (Light World) or, once Agahnim is beaten, the crystals, and the heart
    /// containers.
    Quest { pendants: u8, crystals: u8, hearts: u8, dark_world: bool },
    /// Link's Awakening DX: the instruments of the Sirens (of 8) and the heart containers.
    Instruments { done: u8, hearts: u8 },
    /// The Minish Cap: the elements (of 4) and the hearts.
    Elements { done: u8, hearts: u8 },
    /// Majora's Mask: the boss remains (of 4) and the hearts.
    Remains { done: u8, hearts: u8 },
    /// Oracle of Ages and Seasons: the essences (of 8) and the hearts.
    Essences { done: u8, hearts: u8 },
    /// Fire Emblem: the chapter as the save menu names it (None when it names a place of the world map instead), the
    /// lord whose story it is, the mode and the game's clock.
    Chapter { chapter: Option<String>, lord: Option<&'static str>, mode: Option<&'static str>, hours: u16, minutes: u8 },
    /// Donkey Kong Country: the share its file select shows (of `of`, the most the game counts: 101, 102, 105) and
    /// the game's clock where the save keeps one.
    Complete { percent: u8, of: u8, clock: Option<(u16, u8)> },
    /// Kirby & the Amazing Mirror: the pieces of the mirror found (of 8).
    Shards { done: u8 },
    /// Banjo-Kazooie: the Jiggies (of `of`), the notes and the game's clock, as its game select shows them.
    Jiggies { done: u8, of: u8, notes: u16, hours: u16, minutes: u8 },
    /// GoldenEye 007: the furthest mission done at the hardest difficulty done ("Mission 2.i: Surface", "Secret Agent"),
    /// as its folder select shows them; only "007" once that mode is open (the folder names no mission then).
    Mission { mission: Option<String>, difficulty: &'static str },
    /// Castlevania: Symphony of the Night and Aria of Sorrow: hero, level, map share in tenths of a percent, optional
    /// souls collected, clear flag, and the game's clock.
    Castle { hero: &'static str, level: Option<u8>, map_tenths: u16, souls: Option<(u16, u16)>, cleared: bool, hours: u16, minutes: u8 },
    /// Multi-disc PlayStation RPGs (Final Fantasy VIII, Final Fantasy IX): disc number, active leader (or level alone),
    /// and the game's clock.
    DiscRpg { disc: u8, lead: Option<(String, u8)>, lead_level: Option<u8>, hours: u16, minutes: u8 },
    /// Final Fantasy Tactics: leader name and level, roster size (1..=16), and the game's clock.
    Squad { lead: Option<(String, u8)>, units: u8, hours: u16, minutes: u8 },
    /// Crash Bandicoot 2: crystals (of 25), gems (of 42), and bosses beaten (of 5).
    Crash2 { crystals: u8, gems: u8, bosses: u8 },
    /// Spyro the Dragon: dragons (of 80), gems (of 14,000), and eggs (of 12).
    Spyro { dragons: u8, gems: u16, eggs: u8 },
    /// Metal Gear Solid: difficulty, keycard level (0 if none yet), saves, clear unlocks, and the game's clock.
    Stealth { difficulty: &'static str, card_level: u8, saves: u16, stealth: bool, bandana: bool, hours: u16, minutes: u8 },
    /// Resident Evil 2: scenario, save area, save count, and optional play time.
    Survival { scenario: &'static str, area: &'static str, saves: u16, hours: u16, minutes: u8 },
    /// Sonic the Hedgehog 3 & Knuckles: hero, zone, Chaos or Super Emeralds (of 7), and clear state.
    Emeralds { hero: &'static str, zone: u8, zones_total: u8, chaos: u8, super_emeralds: u8, cleared: bool },
    /// Yoshi's Island: stages cleared (of 54) and 100-point perfect stages.
    Stages { done: u8, of: u8, perfect: u8 },
    /// Secret of Mana: Mana Seeds (of 8) and the party leader.
    ManaSeeds { seeds: u8, lead: Option<(String, u8)> },
    /// The Legend of Zelda (NES): Triforce pieces (of 8), heart containers, and 2nd Quest flag.
    Triforce { pieces: u8, hearts: u8, second_quest: bool },
    /// Super Mario Land 2: 6 Golden Coins (of 6) and cleared stages (of 32).
    GoldenCoins { coins: u8, stages: u8 },
    /// Advance Wars: rank, progression tier, cleared missions/training, War Room maps, unlocked COs, and coins.
    WarRoom { rank_num: u8, rank_name: String, progression: u8, missions: u8, war_room: u8, cos: u8, coins: u16 },
    /// Up to three facts, the most telling first, a measure only where the game itself counts to an end, and the
    /// game's clock where the save keeps one: for games whose progress is a plain count.
    Tally { parts: [Option<Part>; 3], meter: Option<(u16, u16)>, clock: Option<(u16, u8)> },
}

/// One fact of a [`Progress::Tally`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    /// So many of so many.
    Of(Goal, u16, u16),
    /// A count without a known end.
    Count(Counted, u32),
    /// The hero and the level.
    Lead(String, u8),
    /// The hero alone, where the save keeps one progress per hero.
    Hero(&'static str),
    Stage(Stage),
    /// The team's name as the player wrote it.
    Team(String),
    /// The share of the map in tenths of a percent, as the game counts it (it can pass 100).
    MapTenths(u16),
    /// The share of the whole game, as the game counts it.
    Percent(u8),
    /// The furthest level reached, from 1.
    Level(u8),
    /// The difficulty, in the words the table has ("Normal mode").
    Mode(&'static str),
    /// The hardest class a cup was won in.
    Class(CupClass),
    /// The chapter of the story, from 1.
    Chapter(u8),
}

/// What a [`Part::Of`] counts towards the game's own total.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goal {
    Emeralds,
    Bosses,
    Cds,
    Gems,
    Trophies,
    BossKeys,
    Secrets,
    GoldenBananas,
    Cups,
    Fighters,
    Circuits,
    Orbs,
    Treasures,
}

/// What a [`Part::Count`] counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Counted {
    Caught,
    Seen,
    Friends,
    Saves,
    Stars,
    Coins,
    Medals,
}

/// The classes of F-Zero X's Grand Prix, easiest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CupClass {
    Novice,
    Standard,
    Expert,
    Master,
}

/// How far a Sonic game is, in the order it is played.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    /// From 1, as the game numbers them.
    Zone(u8),
    FinalZone,
    MoonZone,
    Cleared,
}

impl Part {
    /// The fact in English, as `Progress::parts` says it.
    pub fn text(&self) -> String {
        match self {
            Part::Of(Goal::Emeralds, n, of) => format!("{n} of {of} emeralds"),
            Part::Of(Goal::Bosses, n, of) => format!("{n} of {of} bosses"),
            Part::Of(Goal::Cds, n, of) => format!("{n} of {of} CDs"),
            Part::Of(Goal::Gems, n, of) => format!("{n} of {of} gems"),
            Part::Of(Goal::Trophies, n, of) => format!("{n} of {of} trophies"),
            Part::Of(Goal::BossKeys, n, of) => format!("{n} of {of} boss keys"),
            Part::Of(Goal::Secrets, n, of) => format!("{n} of {of} secrets"),
            Part::Of(Goal::GoldenBananas, n, of) => format!("{n} of {of} golden bananas"),
            Part::Of(Goal::Cups, n, of) => format!("{n} of {of} cups"),
            Part::Of(Goal::Fighters, n, of) => format!("{n} of {of} fighters"),
            Part::Of(Goal::Circuits, n, of) => format!("{n} of {of} circuits"),
            Part::Of(Goal::Orbs, n, of) => format!("{n} of {of} orbs"),
            Part::Of(Goal::Treasures, n, of) => format!("{n} of {of} treasures"),
            Part::Count(Counted::Caught, n) => format!("{n} caught"),
            Part::Count(Counted::Seen, n) => format!("{n} seen"),
            Part::Count(Counted::Friends, 1) => "1 friend".to_string(),
            Part::Count(Counted::Friends, n) => format!("{n} friends"),
            Part::Count(Counted::Saves, 1) => "1 save".to_string(),
            Part::Count(Counted::Saves, n) => format!("{n} saves"),
            Part::Count(Counted::Stars, 1) => "1 star".to_string(),
            Part::Count(Counted::Stars, n) => format!("{n} stars"),
            Part::Count(Counted::Coins, 1) => "1 coin".to_string(),
            Part::Count(Counted::Coins, n) => format!("{n} coins"),
            Part::Count(Counted::Medals, 1) => "1 medal".to_string(),
            Part::Count(Counted::Medals, n) => format!("{n} medals"),
            Part::Lead(name, level) => format!("{name} Lv. {level}"),
            Part::Hero(name) => (*name).to_string(),
            Part::Stage(Stage::Zone(n)) => format!("Zone {n}"),
            Part::Stage(Stage::FinalZone) => "Final Zone".to_string(),
            Part::Stage(Stage::MoonZone) => "Moon Zone".to_string(),
            Part::Stage(Stage::Cleared) => "Cleared".to_string(),
            Part::Team(name) => format!("Team: {name}"),
            Part::MapTenths(t) => map_share(*t),
            Part::Percent(n) => format!("{n}% complete"),
            Part::Level(n) => format!("Level {n}"),
            Part::Mode(mode) => (*mode).to_string(),
            Part::Class(CupClass::Novice) => "Novice class".to_string(),
            Part::Class(CupClass::Standard) => "Standard class".to_string(),
            Part::Class(CupClass::Expert) => "Expert class".to_string(),
            Part::Class(CupClass::Master) => "Master class".to_string(),
            Part::Chapter(n) => format!("Chapter {n}"),
        }
    }
}

fn clock_part(h: u16, m: u8) -> String {
    format!("game clock {h}:{m:02}")
}

/// A share of the map as the games say it ("50.9% map"), from tenths of a percent.
pub(crate) fn map_share(tenths: u16) -> String {
    let share = format!("{}.{}", tenths / 10, tenths % 10);
    format!("{share}% map")
}

impl Progress {
    /// The line's parts in English ("8 badges", "Charizard Lv. 45", "game clock 31:12": the game's own clock, never to
    /// be taken for the time pocket-ui counted); `case_knows_read::line` puts them in
    /// the interface's language and joins them with " · ".
    pub fn parts(&self) -> Vec<String> {
        let clock = clock_part;
        match self {
            Progress::Pokemon { badges, lead, hours, minutes, .. } => {
                let mut out = vec![match badges {
                    0 => "No badges yet".to_string(),
                    1 => "1 badge".to_string(),
                    n => format!("{n} badges"),
                }];
                out.extend(lead.as_ref().map(|(name, level)| format!("{name} Lv. {level}")));
                out.push(clock(*hours, *minutes));
                out
            }
            Progress::Items { percent, hours, minutes } => vec![format!("{percent}% items"), clock(*hours, *minutes)],
            Progress::Exits { done, of } => vec![format!("{done} of {of} exits")],
            Progress::Stars { done, of } => vec![format!("{done} of {of} stars")],
            Progress::GoldCups { done, of } => vec![format!("{done} of {of} gold cups")],
            Progress::Balloons { done, of } => vec![format!("{done} of {of} golden balloons")],
            Progress::Medals { normal, expert } => {
                let mut out = vec![if *normal == 1 { "1 medal".to_string() } else { format!("{normal} medals") }];
                if *expert > 0 {
                    out.push(format!("{expert} in Expert"));
                }
                out
            }
            Progress::StarSpirits { rescued, level, hours, minutes } => vec![format!("{rescued} of {} Star Spirits", 7), format!("Mario Lv. {level}"), clock(*hours, *minutes)],
            Progress::Spirit { stones, medallions, hearts } => vec![
                if *medallions > 0 { format!("{medallions} of {} medallions", 6) } else { format!("{stones} of {} spiritual stones", 3) },
                format!("{hearts} hearts"),
            ],
            Progress::Party { lead: (name, level), friends } => {
                let mut out = vec![format!("{name} Lv. {level}")];
                match friends {
                    0 => {}
                    1 => out.push("1 friend".to_string()),
                    n => out.push(format!("{n} friends")),
                }
                out
            }
            Progress::Hero { lead, hours, minutes } => {
                let mut out: Vec<String> = lead.iter().map(|(name, level)| format!("{name} Lv. {level}")).collect();
                out.push(clock(*hours, *minutes));
                out
            }
            Progress::Instruments { done, hearts } => vec![format!("{done} of {} instruments", 8), format!("{hearts} hearts")],
            Progress::Elements { done, hearts } => vec![format!("{done} of {} elements", 4), format!("{hearts} hearts")],
            Progress::Remains { done, hearts } => vec![format!("{done} of {} remains", 4), format!("{hearts} hearts")],
            Progress::Essences { done, hearts } => vec![format!("{done} of {} essences", 8), format!("{hearts} hearts")],
            Progress::Chapter { chapter, lord, mode, hours, minutes } => {
                let mut out: Vec<String> = chapter.iter().cloned().collect();
                out.extend(lord.map(str::to_string));
                out.extend(mode.map(str::to_string));
                out.push(clock(*hours, *minutes));
                out
            }
            Progress::Complete { percent, clock, .. } => {
                let mut out = vec![format!("{percent}% complete")];
                out.extend(clock.map(|(h, m)| clock_part(h, m)));
                out
            }
            Progress::Shards { done } => vec![format!("{done} of {} mirror shards", 8)],
            Progress::Mission { mission, difficulty } => mission.iter().cloned().chain([difficulty.to_string()]).collect(),
            Progress::Jiggies { done, notes, hours, minutes, .. } => vec![
                if *done == 1 { "1 Jiggy".to_string() } else { format!("{done} Jiggies") },
                if *notes == 1 { "1 note".to_string() } else { format!("{notes} notes") },
                clock(*hours, *minutes),
            ],
            Progress::Quest { pendants, crystals, hearts, dark_world } => vec![
                if *dark_world { format!("{crystals} of {} crystals", 7) } else { format!("{pendants} of {} pendants", 3) },
                format!("{hearts} hearts"),
            ],
            Progress::Castle { hero, level, map_tenths, souls, hours, minutes, .. } => {
                let mut out = vec![match level {
                    Some(lv) => format!("{hero} Lv. {lv}"),
                    None => (*hero).to_string(),
                }];
                out.push(map_share(*map_tenths));
                if let Some((done, of)) = souls {
                    out.push(format!("{done} of {of} souls"));
                }
                out.push(clock(*hours, *minutes));
                out
            }
            Progress::DiscRpg { disc, lead, lead_level, hours, minutes } => {
                let mut out = vec![format!("Disc {disc}")];
                if let Some((name, lv)) = lead {
                    out.push(format!("{name} Lv. {lv}"));
                } else if let Some(lv) = lead_level {
                    out.push(format!("Lv. {lv}"));
                }
                out.push(clock(*hours, *minutes));
                out
            }
            Progress::Squad { lead, units, hours, minutes } => {
                let mut out: Vec<String> = lead.iter().map(|(name, lv)| format!("{name} Lv. {lv}")).collect();
                out.push(if *units == 1 { "1 unit".to_string() } else { format!("{units} units") });
                out.push(clock(*hours, *minutes));
                out
            }
            Progress::Crash2 { crystals, gems, bosses } => {
                let mut out = vec![
                    format!("{crystals} of {} crystals", 25),
                    format!("{gems} of {} gems", 42),
                ];
                if *bosses > 0 {
                    out.push(format!("{bosses} of {} bosses", 5));
                }
                out
            }
            Progress::Spyro { dragons, gems, eggs } => {
                let mut out = vec![
                    format!("{dragons} of {} dragons", 80),
                    format!("{} of {} gems", crate::case_knows_card::format_thousands(*gems as u32), "14,000"),
                ];
                if *eggs > 0 {
                    out.push(format!("{eggs} of {} eggs", 12));
                }
                out
            }
            Progress::Stealth { difficulty, card_level, saves, stealth, bandana, hours, minutes } => {
                let mut out = vec![(*difficulty).to_string()];
                if *card_level > 0 {
                    out.push(format!("Card Lv. {card_level}"));
                } else if *stealth || *bandana {
                    out.push("Clear run".to_string());
                }
                out.push(if *saves == 1 { "1 save".to_string() } else { format!("{saves} saves") });
                out.push(clock(*hours, *minutes));
                out
            }
            Progress::Survival { scenario, area, saves, hours, minutes } => {
                let mut out = vec![
                    (*scenario).to_string(),
                    (*area).to_string(),
                    if *saves == 1 { "1 save".to_string() } else { format!("{saves} saves") },
                ];
                if *hours > 0 || *minutes > 0 {
                    out.push(clock(*hours, *minutes));
                }
                out
            }
            Progress::Emeralds { hero, zone, chaos, super_emeralds, cleared, .. } => {
                let mut out = vec![
                    (*hero).to_string(),
                    if *cleared { "Cleared".to_string() } else { format!("Zone {}", zone + 1) },
                ];
                if *super_emeralds > 0 {
                    out.push(format!("{super_emeralds} of {} super emeralds", 7));
                } else {
                    out.push(format!("{chaos} of {} emeralds", 7));
                }
                out
            }
            Progress::Stages { done, of, perfect } => {
                let mut out = vec![format!("{done} of {of} stages")];
                if *perfect > 0 {
                    out.push(if *perfect == 1 { "1 perfect stage".to_string() } else { format!("{perfect} perfect stages") });
                }
                out
            }
            Progress::ManaSeeds { seeds, lead } => {
                let mut out = vec![format!("{seeds} of {} mana seeds", 8)];
                if let Some((name, lv)) = lead {
                    out.push(format!("{name} Lv. {lv}"));
                }
                out
            }
            Progress::Triforce { pieces, hearts, second_quest } => {
                let mut out = vec![
                    format!("{pieces} of {} Triforce", 8),
                    format!("{hearts} hearts"),
                ];
                if *second_quest {
                    out.push("2nd Quest".to_string());
                }
                out
            }
            Progress::GoldenCoins { coins, stages } => vec![
                format!("{coins} of {} golden coins", 6),
                format!("{stages} of {} stages", 32),
            ],
            Progress::WarRoom { rank_num, rank_name, progression, missions, war_room, coins, .. } => {
                let mut out = vec![match *progression {
                    4.. => "Advance Clear".to_string(),
                    3 => "Campaign Clear".to_string(),
                    2 => if *missions == 1 { "1 mission".to_string() } else { format!("{missions} missions") },
                    _ => format!("{missions} of {} training", 14),
                }];
                out.push(format!("Rank #{rank_num} {rank_name}"));
                if *progression >= 3 && *war_room > 0 {
                    out.push(format!("{war_room} of {} War Room", 20));
                } else if *coins > 0 {
                    out.push(if *coins == 1 { "1 coin".to_string() } else { format!("{coins} coins") });
                }
                out
            }
            Progress::Tally { parts, clock, .. } => {
                let mut out: Vec<String> = parts.iter().flatten().map(Part::text).collect();
                out.extend(clock.map(|(h, m)| clock_part(h, m)));
                out
            }
        }
    }

    /// The game's own clock (hours, minutes), where the save keeps one: for the line's card and the album's notes.
    pub fn clock(&self) -> Option<(u16, u8)> {
        match *self {
            Progress::Pokemon { hours, minutes, .. }
            | Progress::Items { hours, minutes, .. }
            | Progress::StarSpirits { hours, minutes, .. }
            | Progress::Hero { hours, minutes, .. }
            | Progress::Chapter { hours, minutes, .. }
            | Progress::Jiggies { hours, minutes, .. }
            | Progress::Castle { hours, minutes, .. }
            | Progress::DiscRpg { hours, minutes, .. }
            | Progress::Squad { hours, minutes, .. }
            | Progress::Stealth { hours, minutes, .. } => Some((hours, minutes)),
            // Its clock is not always kept: 0:00 is none.
            Progress::Survival { hours, minutes, .. } => (hours > 0 || minutes > 0).then_some((hours, minutes)),
            Progress::Complete { clock, .. } | Progress::Tally { clock, .. } => clock,
            _ => None,
        }
    }
}

/// A small measure drawn under the line instead of a picture from the game: a bar (Super Metroid's items, Super Mario
/// World's exits) or a row of marks (A Link to the Past's pendants or crystals).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Meter {
    Share { done: u16, of: u16 },
    Marks { done: u8, of: u8 },
}

impl Progress {
    /// The measure under the line, or None (Pokémon: its pictures, `case_knows_art`).
    pub fn meter(&self) -> Option<Meter> {
        match self {
            Progress::Pokemon { .. }
            | Progress::Medals { .. }
            | Progress::Hero { .. }
            | Progress::Party { .. }
            | Progress::Chapter { .. }
            | Progress::Mission { .. }
            | Progress::DiscRpg { .. }
            | Progress::Squad { .. }
            | Progress::Survival { .. } => None,
            Progress::Items { percent, .. } => Some(Meter::Share { done: *percent as u16, of: 100 }),
            Progress::Complete { percent, of, .. } => Some(Meter::Share { done: *percent as u16, of: *of as u16 }),
            Progress::Exits { done, of } | Progress::Stars { done, of } | Progress::GoldCups { done, of } | Progress::Balloons { done, of } | Progress::Stages { done, of, .. } => Some(Meter::Share { done: *done as u16, of: *of as u16 }),
            Progress::StarSpirits { rescued, .. } => Some(Meter::Marks { done: *rescued, of: 7 }),
            Progress::Spirit { stones, medallions, .. } => Some(if *medallions > 0 { Meter::Marks { done: *medallions, of: 6 } } else { Meter::Marks { done: *stones, of: 3 } }),
            Progress::Instruments { done, .. } => Some(Meter::Marks { done: *done, of: 8 }),
            Progress::Elements { done, .. } => Some(Meter::Marks { done: *done, of: 4 }),
            Progress::Essences { done, .. } => Some(Meter::Marks { done: *done, of: 8 }),
            Progress::Shards { done } => Some(Meter::Marks { done: *done, of: 8 }),
            Progress::Jiggies { done, of, .. } => Some(Meter::Share { done: *done as u16, of: *of as u16 }),
            Progress::Remains { done, .. } => Some(Meter::Marks { done: *done, of: 4 }),
            Progress::Quest { pendants, crystals, dark_world, .. } => Some(if *dark_world { Meter::Marks { done: *crystals, of: 7 } } else { Meter::Marks { done: *pendants, of: 3 } }),
            Progress::Castle { map_tenths, souls, .. } => {
                let of = if souls.is_some() { 1000 } else { 2006 };
                Some(Meter::Share { done: (*map_tenths).min(of), of })
            }
            Progress::Crash2 { crystals, gems, .. } => Some(Meter::Share { done: *crystals as u16 + *gems as u16, of: 67 }),
            Progress::Spyro { dragons, .. } => Some(Meter::Share { done: *dragons as u16, of: 80 }),
            Progress::Stealth { card_level, .. } => (*card_level > 0).then_some(Meter::Marks { done: (*card_level).min(7), of: 7 }),
            Progress::Emeralds { chaos, super_emeralds, .. } => Some(Meter::Marks { done: if *super_emeralds > 0 { *super_emeralds } else { *chaos }, of: 7 }),
            Progress::ManaSeeds { seeds, .. } => Some(Meter::Marks { done: *seeds, of: 8 }),
            Progress::Triforce { pieces, .. } => Some(Meter::Marks { done: *pieces, of: 8 }),
            Progress::GoldenCoins { coins, .. } => Some(Meter::Marks { done: *coins, of: 6 }),
            Progress::WarRoom { progression, missions, war_room, .. } => Some(match *progression {
                3.. => Meter::Share { done: (*war_room as u16).min(20), of: 20 },
                2 => Meter::Share { done: (*missions as u16).min(19), of: 19 },
                _ => Meter::Share { done: (*missions as u16).min(14), of: 14 },
            }),
            // Few enough to tell apart: a mark each, as the other games' stones and crystals.
            Progress::Tally { meter, .. } => meter.map(|(done, of)| match (u8::try_from(done), u8::try_from(of)) {
                (Ok(done), Ok(of @ 0..=8)) => Meter::Marks { done, of },
                _ => Meter::Share { done, of },
            }),
        }
    }
}

/// What the saves add for the pictures read from the player's own ROM (`case_knows_art`): the team by species (the
/// GBA games' internal numbers, 412 an egg; Gold, Silver and Crystal's 1 to 251, 0xFD an egg) and which badges are won
/// (Gold, Silver and Crystal: Johto's, the ones on the trainer card). Empty for Red, Blue and Yellow.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TeamArt {
    pub team: Vec<u16>,
    /// Bit n: badge n + 1 is won.
    pub badges: u8,
}

/// What a read remembers for the next one, for games whose save holds several files and doesn't say which was
/// played last (Super Mario World, A Link to the Past): a fingerprint of each valid file and the one played. The file
/// whose bytes changed since is the one being played.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Memory {
    /// Per file: a fingerprint of its bytes, 0 for an empty or damaged one.
    pub prints: Vec<u32>,
    pub current: Option<usize>,
}

/// Reads `save` as `release`'s battery save. None when it isn't one the game would load as it is, or says nothing
/// to show; with it what to remember for the next read.
pub fn read(release: &Release, save: &[u8], before: Option<&Memory>) -> (Option<Progress>, Memory) {
    let (progress, _, memory) = read_with_card(release, save, before);
    (progress, memory)
}

/// Reads `save` as `release`'s battery save, returning both the compact [`Progress`] line and the structured
/// [`crate::case_knows_card::ProgressCard`] built from the exact same checksum-verified slot.
pub fn read_with_card(
    release: &Release,
    save: &[u8],
    before: Option<&Memory>,
) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>, Memory) {
    let generic = |(p, m): (Option<Progress>, Memory)| {
        let card = p.as_ref().map(crate::case_knows_card::ProgressCard::from_progress);
        (p, card, m)
    };
    let single = |(p, c): (Option<Progress>, Option<crate::case_knows_card::ProgressCard>)| (p, c, Memory::default());
    use crate::case_knows_portable::*;
    use crate::case_knows_retro::*;
    match release.kind {
        Gen1 => single(gen1_with_card(save, release.lang)),
        GoldSilver | Crystal => single(gen2_with_card(save, release.lang, release.kind == Crystal)),
        RubySapphire | Emerald | FireRedLeafGreen => single(gen3_with_card(save, release.kind)),
        SuperMetroid => super_metroid_with_card(save, before),
        ZeroMission => zero_mission_with_card(save, before),
        MarioWorld => mario_world_with_card(save, (0, 3 * 0x8F, 3), before),
        AllStarsWorld => mario_world_with_card(save, (0x1000, 0x23C, 4), before),
        LinkToThePast => link_to_the_past_with_card(save, before),
        Mario64 => mario_64_with_card(save, before),
        Ocarina => ocarina_with_card(save, before),
        PaperMario => generic((paper_mario(save), Memory::default())),
        MarioKart64 => generic((mario_kart_64(save), Memory::default())),
        StarFox64 => generic((star_fox_64(save), Memory::default())),
        DiddyKongRacing => generic(diddy_kong_racing(save, before)),
        FinalFantasy6 => final_fantasy_6_with_card(save, before),
        EarthBound => earthbound_with_card(save, before),
        LinksAwakening => links_awakening_with_card(save, before),
        MinishCap => generic(minish_cap(save, before)),
        MajorasMask => majoras_mask_with_card(save, before),
        OracleOfAges => generic(oracle(save, true, before)),
        OracleOfSeasons => generic(oracle(save, false, before)),
        FireEmblem7 => generic(fire_emblem(save, false, before)),
        FireEmblem8 => generic(fire_emblem(save, true, before)),
        DonkeyKong1 | DonkeyKong2 | DonkeyKong3 => generic(donkey_kong(save, release.kind, before)),
        ChronoTrigger => chrono_trigger_with_card(save, before),
        GoldenSun => generic(golden_sun(save, false, before)),
        GoldenSunLostAge => generic(golden_sun(save, true, before)),
        KirbyMirror => generic(kirby_mirror(save, before)),
        MarioRpg => generic(mario_rpg(save, before)),
        Lufia2 => generic(lufia_2(save, before)),
        MysteryDungeonRed => generic((mystery_dungeon_red(save), Memory::default())),
        FinalFantasy6Advance => final_fantasy_6_advance_with_card(save, before),
        TacticsOgre => generic((tactics_ogre(save), Memory::default())),
        BreathOfFire2 => generic(breath_of_fire_2(save, before)),
        SuperstarSaga => generic(superstar_saga(save, before)),
        Mother3 => generic(mother_3(save, before)),
        BanjoKazooie => generic(banjo_kazooie(save, before)),
        MetroidFusion => generic(metroid_fusion(save, before)),
        GoldenEye => generic(goldeneye(save, before)),
        DiamondPearl | Platinum | HeartGoldSoulSilver => single(gen4_with_card(save, release.kind)),
        BlackWhite | BlackWhite2 => single(gen5_with_card(save, release.kind)),
        FinalFantasy7 => crate::case_knows_ps1::read_ff7(release.crc, save, before),
        SymphonyOfTheNight => crate::case_knows_ps1::read_sotn(release.crc, save, before),
        FinalFantasy8 => crate::case_knows_ps1::read_ff8(release.crc, save, before),
        FinalFantasy9 => crate::case_knows_ps1::read_ff9(release.crc, save, before),
        FinalFantasyTactics => crate::case_knows_ps1::read_fft(release.crc, save, before),
        CrashBandicoot2 => crate::case_knows_ps1::read_crash2(release.crc, save, before),
        Spyro1 => crate::case_knows_ps1::read_spyro1(release.crc, save, before),
        MetalGearSolid => crate::case_knows_ps1::read_mgs(release.crc, save, before),
        ResidentEvil2 => crate::case_knows_ps1::read_re2(release.crc, save, before),
        Sonic3Knuckles => sonic_3_knuckles_with_card(save, before),
        AriaOfSorrow => aria_of_sorrow_with_card(save, before),
        YoshisIsland => yoshis_island_with_card(save, before),
        SecretOfMana => secret_of_mana_with_card(save, before),
        Zelda1 => zelda_1_with_card(save, before),
        MarioLand2 => mario_land_2_with_card(save, before),
        AdvanceWars => single(advance_wars_with_card(save)),
        ExplorersOfSky => generic((explorers_of_sky(save), Memory::default())),
        MysteryDungeonBlue => generic((mystery_dungeon_blue(save), Memory::default())),
        SonicRush => generic((sonic_rush(save), Memory::default())),
        SonicAdvance => generic((sonic_advance(save), Memory::default())),
        SonicAdvance2 => generic((sonic_advance_2(save), Memory::default())),
        SonicAdvance3 => generic((sonic_advance_3(save), Memory::default())),
        WarioLand4 => generic(wario_land_4(save, before)),
        ChainOfMemories => generic(chain_of_memories(save, release.crc == KINGDOM_HEARTS_EUROPE, before)),
        CircleOfTheMoon => generic(circle_of_the_moon(save, before)),
        PinballRubySapphire => generic((pinball_ruby_sapphire(save), Memory::default())),
        CrashBandicoot => generic(crate::case_knows_ps1::read_crash1(release.crc, save, before)),
        CrashTeamRacing => generic(crate::case_knows_ps1::read_ctr(release.crc, save, before)),
        SilentHill => generic((crate::case_knows_ps1::read_silent_hill(release.crc, save), Memory::default())),
        ChronoCross => generic(crate::case_knows_ps1::read_chrono_cross(release.crc, save, before)),
        TombRaider2 => generic(crate::case_knows_ps1::read_tomb_raider_2(release.crc, save, before)),
        BanjoTooie => generic(banjo_tooie(save, release.crc, before)),
        DonkeyKong64 => generic(donkey_kong_64(save, before)),
        FZeroX => generic((f_zero_x(save), Memory::default())),
        SmashBros64 => generic((smash_bros_64(save, release.crc), Memory::default())),
        MarioParty => generic((mario_party(save), Memory::default())),
        SuperMarioKart => generic((super_mario_kart(save), Memory::default())),
        SuperPunchOut => generic(super_punch_out(save, before)),
        ActRaiser => generic((actraiser(save, release.crc), Memory::default())),
        FinalFantasy1 => generic((final_fantasy_1(save), Memory::default())),
        KirbysAdventure => generic(kirbys_adventure(save, release.crc, before)),
        WarioLand1 => generic(wario_land_1(save, before)),
        WarioLand2 => generic((wario_land_2(save), Memory::default())),
        WarioLand3 => generic((wario_land_3(save), Memory::default())),
        PokemonTradingCardGame => generic((pokemon_trading_card_game(save), Memory::default())),
        ShiningForce => generic(shining_force(save, before)),
    }
}

pub(crate) fn u16le(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

pub(crate) fn u32le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The sum of `b`'s little-endian 32-bit words; None when it is not whole words.
pub(crate) fn sum_u32le(b: &[u8]) -> Option<u32> {
    (b.len() % 4 == 0).then(|| (0..b.len() / 4).fold(0u32, |a, w| a.wrapping_add(u32le(b, 4 * w))))
}

/// The little-endian 16-bit words of `b` added up with every carry added back in (0xFFFF when a block holds its own
/// ones' complement sum); None when it is not whole words.
pub(crate) fn folded_u16le(b: &[u8]) -> Option<u16> {
    if b.len() % 2 != 0 {
        return None;
    }
    Some((0..b.len() / 2).fold(0u16, |a, w| {
        let (sum, carry) = a.overflowing_add(u16le(b, 2 * w));
        sum + carry as u16
    }))
}

/// `n` bits (at most 32) of a bit stream from bit `at` on, each byte's and the value's lowest bit first; None past its end.
pub(crate) fn bits_lsb(b: &[u8], at: usize, n: usize) -> Option<u32> {
    let mut v = 0;
    for j in 0..n.min(32) {
        v |= u32::from((b.get((at + j) >> 3)? >> ((at + j) & 7)) & 1) << j;
    }
    Some(v)
}

/// A small fingerprint of a file's bytes (FNV-1a), to tell which changed between two reads.
pub(crate) fn print(b: &[u8]) -> u32 {
    b.iter().fold(0x811C_9DC5u32, |h, &x| (h ^ x as u32).wrapping_mul(0x0100_0193)).max(1)
}

/// The file being played among `valid` (index, fingerprint), going by what the last read saw.
pub(crate) fn pick(valid: &[(usize, u32)], files: usize, before: Option<&Memory>) -> Memory {
    let mut prints = vec![0; files];
    for (i, p) in valid {
        prints[*i] = *p;
    }
    let current = if valid.len() == 1 {
        Some(valid[0].0)
    } else if let Some(m) = before.filter(|m| m.prints.len() == files) {
        let changed: Vec<usize> = valid.iter().filter(|(i, p)| m.prints[*i] != *p).map(|(i, _)| *i).collect();
        match changed.as_slice() {
            [one] => Some(*one),
            // Nothing changed: the one played before, if it is still there.
            // (A damaged cache line may name a file past the last.)
            [] => m.current.filter(|c| prints.get(*c).is_some_and(|p| *p != 0)),
            // Several at once (a file copied in the game's own menu): the one played before if it is among them.
            many => m.current.filter(|c| many.contains(c)),
        }
    } else {
        None
    };
    Memory { prints, current }
}

/// A Pokémon's name as the game shows it, from its letters in the Game Boy games' table (`gen2`: Gold, Silver and
/// Crystal's). None for a letter that isn't a plain one (Japanese, a glitch), so a name is never shown half.
fn gb_name(bytes: &[u8], lang: Lang, gen2: bool) -> Option<String> {
    let mut out = String::new();
    for &b in bytes {
        let c = match b {
            0x50 => break,
            0x80..=0x99 => (b'A' + (b - 0x80)) as char,
            0xA0..=0xB9 => (b'a' + (b - 0xA0)) as char,
            0xF6..=0xFF => (b'0' + (b - 0xF6)) as char,
            0x7F => ' ',
            0x9A => '(',
            0x9B => ')',
            0x9C => ':',
            0xE0 => '\'',
            0xE3 => '-',
            0xE6 => '?',
            0xE7 => '!',
            0xE8 | 0xF2 => '.',
            0xF3 => '/',
            0xF4 => ',',
            0xEF | 0xF5 => continue, // ♂ ♀: the interface's faces have no such letters; "Nidoran" is still right.
            0xBA => 'à',
            0xBB => 'è',
            0xBC => 'é',
            0xBD => 'ù',
            0xC0 => 'Ä',
            0xC1 => 'Ö',
            0xC2 => 'Ü',
            0xC3 => 'ä',
            0xC4 => 'ö',
            0xC5 => 'ü',
            _ => gb_accent(b, lang, gen2)?,
        };
        out.push(c);
    }
    let out = out.trim().to_string();
    (!out.is_empty()).then(|| shown_name(&out))
}

/// The letters the Game Boy tables give each language beyond the shared ones (PKHeX's `StringConverter1/2`).
fn gb_accent(b: u8, lang: Lang, gen2: bool) -> Option<char> {
    if gen2 && matches!(lang, Fr | De) {
        return Some(match b {
            0xBE => 'ß',
            0xBF => 'ç',
            0xC6 => 'ë',
            0xC7 => 'ï',
            0xC8 => 'â',
            0xC9 => 'ô',
            0xCA => 'û',
            0xCB => 'ê',
            0xCC => 'î',
            0xCD => 'Ù',
            0xCE => 'Ú',
            0xCF => 'á',
            _ => return None,
        });
    }
    Some(match b {
        0xBE => 'À',
        0xBF => 'Á',
        0xC6 => 'È',
        0xC7 => 'É',
        0xC8 => 'Ì',
        0xC9 => 'Í',
        0xCA => 'Ñ',
        0xCB => 'Ò',
        0xCC => 'Ó',
        0xCD => 'Ù',
        0xCE => 'Ú',
        0xCF => 'á',
        0xD0 => 'ì',
        0xD1 => 'í',
        0xD2 => 'ñ',
        0xD3 => 'ò',
        0xD4 => 'ó',
        0xD5 => 'ú',
        _ => return None,
    })
}

/// The GBA games' letters (PKHeX's `G3_EN`, the Western table): None for any other.
fn gba_name(bytes: &[u8]) -> Option<String> {
    const LATIN: &str = " ÀÁÂÇÈÉÊËÌ\0ÎÏÒÓÔŒÙÚÛÑßàá\0çèéêëì\0îïòóôœùúûñºª\0&+";
    let mut out = String::new();
    for &b in bytes {
        let c = match b {
            0xFF => break,
            0x00..=0x2E => LATIN.chars().nth(b as usize).filter(|c| *c != '\0')?,
            0xA1..=0xAA => (b'0' + (b - 0xA1)) as char,
            0xAB => '!',
            0xAC => '?',
            0xAD => '.',
            0xAE => '-',
            0xB3 => '\'',
            0xB4 => '\'',
            0xB5 | 0xB6 => continue, // ♂ ♀
            0xB8 => ',',
            0xBA => '/',
            0xBB..=0xD4 => (b'A' + (b - 0xBB)) as char,
            0xD5..=0xEE => (b'a' + (b - 0xD5)) as char,
            0xF0 => ':',
            0xF1 => 'Ä',
            0xF2 => 'Ö',
            0xF3 => 'Ü',
            0xF4 => 'ä',
            0xF5 => 'ö',
            0xF6 => 'ü',
            _ => return None,
        };
        out.push(c);
    }
    let out = out.trim().to_string();
    (!out.is_empty()).then(|| shown_name(&out))
}

/// A name in capitals as the old games write every Pokémon ("CHARIZARD", "MR.MIME", "FARFETCH'D") in the case a
/// sentence uses ("Charizard", "Mr.Mime", "Farfetch'd"). A name with a small letter in it is the player's own spelling
/// and stays as it is.
fn shown_name(name: &str) -> String {
    if name.chars().any(char::is_lowercase) {
        return name.to_string();
    }
    let mut out = String::new();
    let mut prev: Option<char> = None;
    for c in name.chars() {
        let starts = prev.is_none_or(|p| !p.is_alphabetic() && p != '\'');
        if starts { out.push(c) } else { out.extend(c.to_lowercase()) }
        prev = Some(c);
    }
    out
}

/// Red, Blue and Yellow (Western): the bank 1 block from the player's name to its checksum byte (PKHeX `SAV1Offsets::INT`).
fn gen1_with_card(s: &[u8], lang: Lang) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>) {
    const OT: usize = 0x2598;
    const SUM: usize = 0x3523;
    const BADGES: usize = 0x2602;
    const TIME: usize = 0x2CED;
    const PARTY: usize = 0x2F2C;
    if s.len() < 0x8000 {
        return (None, None);
    }
    let sum = s[OT..SUM].iter().fold(0u8, |a, b| a.wrapping_add(*b));
    if !sum != s[SUM] {
        return (None, None);
    }
    let (hours, maxed, minutes) = (s[TIME] as u16, s[TIME + 1] != 0, s[TIME + 2]);
    if minutes > 59 || s[TIME + 3] > 59 {
        return (None, None);
    }
    let (hours, minutes) = if maxed { (255, 59) } else { (hours, minutes) };
    let count = s[PARTY] as usize;
    if count > 6 || s[PARTY + 1 + count] != 0xFF {
        return (None, None);
    }
    let mut lead = None;
    let mut members = Vec::new();
    for i in 0..count {
        let base = PARTY + 8 + i * 44;
        let level = s[base + 0x21];
        if !(1..=100).contains(&level) {
            if i == 0 {
                return (None, None);
            }
            continue;
        }
        let cur_hp = u16::from_be_bytes([s[base + 1], s[base + 2]]);
        let max_hp = u16::from_be_bytes([s[base + 0x22], s[base + 0x23]]);
        let hp = ((1..=999).contains(&max_hp) && cur_hp <= max_hp).then_some((cur_hp, max_hp));
        let nick_at = PARTY + 0x152 + i * 11;
        let name = gb_name(&s[nick_at..nick_at + 11], lang, false);
        if i == 0 {
            lead = name.clone().map(|n| (n, level));
        }
        if let Some(name) = name {
            members.push(crate::case_knows_card::PartyMember { name, level, hp, is_egg: false, icon_index: None });
        }
    }
    let badge_bits = s[BADGES];
    let progress = Progress::Pokemon { badges: badge_bits.count_ones() as u8, lead, hours, minutes, art: TeamArt::default() };
    let pokedex = crate::case_knows_card::count_bits(&s[0x25A3..0x25B6], 151);
    let money = crate::case_knows_card::bcd3_be(&s[0x25F3..0x25F6]);
    let card = crate::case_knows_card::pokemon_card(&progress, members, badge_bits as u16, 8, Some((pokedex, 151)), money);
    (Some(progress), Some(card))
}

/// Gold, Silver and Crystal (Western): the block from 0x2009 to the end the checksum covers (PKHeX `SAV2Offsets`).
fn gen2_with_card(s: &[u8], lang: Lang, crystal: bool) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>) {
    let (time, badges, party, end, sum_at, dex_at, money_at) = if crystal {
        (0x2052, 0x23E5, 0x2865, 0x2B82, 0x2D0D, 0x2A27, 0x23DC)
    } else {
        (0x2053, 0x23E4, 0x288A, 0x2D68, 0x2D69, 0x2A4C, 0x23DB)
    };
    if s.len() < 0x8000 {
        return (None, None);
    }
    let sum = s[0x2009..=end].iter().fold(0u16, |a, b| a.wrapping_add(*b as u16));
    if sum != u16le(s, sum_at) {
        return (None, None);
    }
    let hours = u16::from_be_bytes([s[time], s[time + 1]]);
    let (minutes, seconds) = (s[time + 2], s[time + 3]);
    if minutes > 59 || seconds > 59 || hours > 999 {
        return (None, None);
    }
    let count = s[party] as usize;
    if count > 6 || s[party + 1 + count] != 0xFF {
        return (None, None);
    }
    // The team list: count, species (0xFD an egg) and 0xFF, six of 48 bytes, six trainer names, six names (11 each).
    let mut lead = None;
    let mut members = Vec::new();
    for i in 0..count {
        let is_egg = s[party + 1 + i] == 0xFD;
        if is_egg {
            members.push(crate::case_knows_card::PartyMember {
                name: "Egg".into(),
                level: 0,
                hp: None,
                is_egg: true,
                icon_index: Some(i),
            });
            continue;
        }
        let base = party + 8 + i * 48;
        let level = s[base + 0x1F];
        if !(1..=100).contains(&level) {
            if lead.is_none() {
                return (None, None);
            }
            continue;
        }
        let cur_hp = u16::from_be_bytes([s[base + 0x22], s[base + 0x23]]);
        let max_hp = u16::from_be_bytes([s[base + 0x24], s[base + 0x25]]);
        let hp = ((1..=999).contains(&max_hp) && cur_hp <= max_hp).then_some((cur_hp, max_hp));
        let at = party + 8 + 6 * 48 + 6 * 11 + i * 11;
        let name = gb_name(&s[at..at + 11], lang, true);
        if lead.is_none() {
            lead = name.clone().map(|n| (n, level));
        }
        if let Some(name) = name {
            members.push(crate::case_knows_card::PartyMember { name, level, hp, is_egg: false, icon_index: Some(i) });
        }
    }
    let johto = s[badges];
    let kanto = s[badges + 1];
    let art = TeamArt { team: s[party + 1..party + 1 + count].iter().map(|&sp| sp as u16).collect(), badges: johto };
    let total_badges = (johto.count_ones() + kanto.count_ones()) as u8;
    let progress = Progress::Pokemon { badges: total_badges, lead, hours, minutes, art };
    let pokedex = crate::case_knows_card::count_bits(&s[dex_at..dex_at + 32], 251);
    let money_val = ((s[money_at] as u32) << 16) | ((s[money_at + 1] as u32) << 8) | (s[money_at + 2] as u32);
    let money = (money_val <= 999_999).then_some(money_val);
    let (bits, total) = if kanto != 0 { (johto as u16 | ((kanto as u16) << 8), 16) } else { (johto as u16, 8) };
    let card = crate::case_knows_card::pokemon_card(&progress, members, bits, total, Some((pokedex, 251)), money);
    (Some(progress), Some(card))
}

/// The DS games' CRC-16 (CCITT, from 0xFFFF; PKHeX `Checksums.CRC16_CCITT`) over a block of the save, a byte at a time
/// by a table (the blocks are up to 62 KiB, read on a handheld).
pub(crate) fn crc16_ccitt(b: &[u8]) -> u16 {
    crc16(0xFFFF, b)
}

/// The same polynomial from 0 (CRC-16/XMODEM), as Crash Team Racing sums its save.
pub(crate) fn crc16_xmodem(b: &[u8]) -> u16 {
    crc16(0, b)
}

fn crc16(start: u16, b: &[u8]) -> u16 {
    const TABLE: [u16; 256] = {
        let mut t = [0u16; 256];
        let mut i = 0;
        while i < 256 {
            let mut c = (i as u16) << 8;
            let mut k = 0;
            while k < 8 {
                c = if c & 0x8000 != 0 { (c << 1) ^ 0x1021 } else { c << 1 };
                k += 1;
            }
            t[i] = c;
            i += 1;
        }
        t
    };
    b.iter().fold(start, |c, &x| (c << 8) ^ TABLE[((c >> 8) as u8 ^ x) as usize])
}

/// The egg's and Manaphy's egg's numbers among the DS icons (the games' own: after species 493).
pub const DS_EGG: u16 = 494;
pub const DS_MANAPHY_EGG: u16 = 495;

/// One Pokémon of a DS team, unscrambled: its species, whether it is an egg, its level, its name (None when a letter
/// isn't a plain one).
struct DsMon {
    species: u16,
    egg: bool,
    level: u8,
    name: Option<String>,
}

/// Where each of the four 32-byte parts is stored, for each of the 24 orders (`PokeCrypto.BlockPosition`).
const DS_ORDER: [[u8; 4]; 24] = [
    [0, 1, 2, 3], [0, 1, 3, 2], [0, 2, 1, 3], [0, 3, 1, 2], [0, 2, 3, 1], [0, 3, 2, 1], [1, 0, 2, 3], [1, 0, 3, 2],
    [2, 0, 1, 3], [3, 0, 1, 2], [2, 0, 3, 1], [3, 0, 2, 1], [1, 2, 0, 3], [1, 3, 0, 2], [2, 1, 0, 3], [3, 1, 0, 2],
    [2, 3, 0, 1], [3, 2, 0, 1], [1, 2, 3, 0], [1, 3, 2, 0], [2, 1, 3, 0], [3, 1, 2, 0], [2, 3, 1, 0], [3, 2, 1, 0],
];

/// The DS games' scrambling: each 16-bit word XORed with the next number of their random sequence from `seed`.
fn ds_crypt(b: &[u8], mut seed: u32) -> Vec<u8> {
    b.chunks(2)
        .flat_map(|w| {
            seed = seed.wrapping_mul(0x41C6_4E6D).wrapping_add(0x6073);
            (u16::from_le_bytes([w[0], w[1]]) ^ (seed >> 16) as u16).to_le_bytes()
        })
        .collect()
}

/// A party Pokémon of a DS game (236 bytes in generation 4, 220 in 5): 128 bytes in four parts, scrambled with the
/// Pokémon's checksum and stored in one of 24 orders by its personality; the battle stats after them scrambled with the
/// personality. None when the checksum (the sum of the unscrambled words) fails, or a value is one the game can't have.
fn ds_mon(m: &[u8], gen5: bool) -> Option<DsMon> {
    let (pid, sum) = (u32le(m, 0), u16le(m, 6));
    let data = ds_crypt(m.get(8..136)?, sum as u32);
    if (0..64).fold(0u16, |a, i| a.wrapping_add(u16le(&data, i * 2))) != sum {
        return None;
    }
    let order = DS_ORDER[(((pid >> 13) & 31) % 24) as usize];
    let part = |i: usize| &data[order[i] as usize * 32..order[i] as usize * 32 + 32];
    let species = u16le(part(0), 0);
    let egg = u32le(part(1), 0x10) & (1 << 30) != 0;
    let level = *ds_crypt(m.get(136..)?, pid).get(4)?;
    let last = if gen5 { 649 } else { 493 };
    if !(1..=last).contains(&species) || !(1..=100).contains(&level) {
        return None;
    }
    let name = if gen5 { g5_name(&part(2)[..22]) } else { g4_name(&part(2)[..22]) };
    Some(DsMon { species, egg, level, name })
}

/// The team of a DS save's party block: `count` Pokémon of `size` bytes from `at`. The lead is the first that isn't an
/// egg (None when one before it can't be read: it might have been the lead); the team for the pictures is left empty
/// when any Pokémon fails its checksum.
fn ds_team(
    b: &[u8],
    at: usize,
    count: usize,
    size: usize,
    gen5: bool,
) -> Option<(Option<(String, u8)>, Vec<u16>, Vec<crate::case_knows_card::PartyMember>)> {
    let mut lead = None;
    let mut team = Some(Vec::new());
    let mut members = Vec::new();
    let mut unsure = false;
    for i in 0..count {
        let mon = ds_mon(b.get(at + i * size..at + (i + 1) * size)?, gen5);
        match (&mon, &mut team) {
            (Some(m), Some(t)) => t.push(match (m.egg, m.species) {
                (true, 490) => DS_MANAPHY_EGG,
                (true, _) => DS_EGG,
                (false, sp) => sp,
            }),
            (None, t) => *t = None,
            _ => {}
        }
        if let Some(m) = &mon {
            if m.egg {
                members.push(crate::case_knows_card::PartyMember {
                    name: "Egg".into(),
                    level: 0,
                    hp: None,
                    is_egg: true,
                    icon_index: Some(i),
                });
            } else if let Some(name) = &m.name {
                members.push(crate::case_knows_card::PartyMember {
                    name: name.clone(),
                    level: m.level,
                    hp: None,
                    is_egg: false,
                    icon_index: Some(i),
                });
            }
        }
        match mon {
            None => unsure = true,
            Some(m) if !m.egg && lead.is_none() && !unsure => lead = Some(m.name.map(|n| (n, m.level))),
            _ => {}
        }
    }
    Some((lead.flatten(), team.unwrap_or_default(), members))
}

/// Diamond, Pearl, Platinum, HeartGold and SoulSilver: the general block (badges, clock, team) is kept twice, at 0 and
/// 0x40000, each with a footer of its save's counters, its size and the CRC-16 of the block (Diamond, Pearl, Platinum:
/// all before the footer's 0x14 bytes; HeartGold and SoulSilver: before its last 0x10). The newer valid copy counts,
/// by the save counter, then the block's own counter, as the game decides (PKHeX `SAV4BlockDetection`).
fn gen4_with_card(s: &[u8], kind: Kind) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>) {
    const PARTITION: usize = 0x40000;
    let (size, covered, trainer, party) = match kind {
        DiamondPearl => (0xC100, 0xC100 - 0x14, 0x64, 0x98),
        Platinum => (0xCF2C, 0xCF2C - 0x14, 0x68, 0xA0),
        _ => (0xF628, 0xF628 - 0x10, 0x64, 0x98),
    };
    let copy = |base: usize| -> Option<((u32, u32), &[u8])> {
        let b = s.get(base..base + size)?;
        let foot = size - 0x14;
        (u32le(b, foot + 8) as usize == size && crc16_ccitt(&b[..covered]) == u16le(b, size - 2)).then(|| ((u32le(b, foot), u32le(b, foot + 4)), b))
    };
    // The second first: of two copies the same age the first counts.
    let Some((_, g)) = [PARTITION, 0].into_iter().filter_map(copy).max_by(|a, b| newer(a.0 .0, b.0 .0).then(newer(a.0 .1, b.0 .1))) else {
        return (None, None);
    };
    let t = trainer;
    let (hours, minutes, seconds) = (u16le(g, t + 0x22), g[t + 0x24], g[t + 0x25]);
    if minutes > 59 || seconds > 59 || hours > 999 {
        return (None, None);
    }
    let johto = g[t + 0x1A];
    let kanto = if kind == HeartGoldSoulSilver { g[t + 0x1F] } else { 0 };
    let count = g[party - 4] as usize;
    if count > 6 {
        return (None, None);
    }
    let Some((lead, team, members)) = ds_team(g, party, count, 236, false) else {
        return (None, None);
    };
    let badges = (johto.count_ones() + kanto.count_ones()) as u8;
    let progress = Progress::Pokemon { badges, lead, hours, minutes, art: TeamArt { team, badges: johto } };
    let (bits, total) = if kind == HeartGoldSoulSilver && kanto != 0 { (johto as u16 | ((kanto as u16) << 8), 16) } else { (johto as u16, 8) };
    let card = crate::case_knows_card::pokemon_card(&progress, members, bits, total, None, None);
    (Some(progress), Some(card))
}

/// Black, White, Black 2 and White 2: blocks at fixed places, each followed by its CRC-16 (two bytes after its end)
/// and the same sum again in the table of all blocks' sums (PKHeX `SaveBlockAccessor5BW`/`B2W2`): the party, the
/// trainer's data (clock at 0x24) and the block with the badges' bits (0x04).
fn gen5_with_card(s: &[u8], kind: Kind) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>) {
    let (trainer_len, misc, misc_len, sums) = if kind == BlackWhite { (0x68, 0x21200, 0xEC, 0x23F00) } else { (0xB0, 0x21100, 0xF0, 0x25F00) };
    let block = |at: usize, len: usize, index: usize| -> Option<&[u8]> {
        let b = s.get(at..at + len)?;
        let sum = crc16_ccitt(b);
        (u16le(s.get(at + len + 2..at + len + 4)?, 0) == sum && u16le(s.get(sums + 2 * index..sums + 2 * index + 2)?, 0) == sum).then_some(b)
    };
    let (Some(party), Some(trainer), Some(misc)) = (block(0x18E00, 0x534, 26), block(0x19400, trainer_len, 27), block(misc, misc_len, 52)) else {
        return (None, None);
    };
    let (hours, minutes, seconds) = (u16le(trainer, 0x24), trainer[0x26], trainer[0x27]);
    if minutes > 59 || seconds > 59 || hours > 999 {
        return (None, None);
    }
    let count = party[4] as usize;
    if count > 6 {
        return (None, None);
    }
    let Some((lead, team, members)) = ds_team(party, 8, count, 220, true) else {
        return (None, None);
    };
    let bits = misc[4];
    let progress = Progress::Pokemon { badges: bits.count_ones() as u8, lead, hours, minutes, art: TeamArt { team, badges: bits } };
    let card = crate::case_knows_card::pokemon_card(&progress, members, bits as u16, 8, None, None);
    (Some(progress), Some(card))
}

/// Generation 4's letters (PKHeX `StringConverter4Util`, the international table): digits, A–Z, a–z, the Latin-1
/// letters and some signs; None for any other (a Japanese or Korean name), so a name is never shown half.
fn g4_name(b: &[u8]) -> Option<String> {
    let mut out = String::new();
    for w in b.chunks(2) {
        let v = u16::from_le_bytes([w[0], w[1]]);
        let c = match v {
            0xFFFF => break,
            0x0121..=0x012A => (b'0' + (v - 0x0121) as u8) as char,
            0x012B..=0x0144 => (b'A' + (v - 0x012B) as u8) as char,
            0x0145..=0x015E => (b'a' + (v - 0x0145) as u8) as char,
            // À to ÿ in Latin-1's order, but for × and ÷ (two other signs there).
            0x015F..=0x019E if v != 0x0176 && v != 0x0196 => char::from_u32(0xC0 + (v - 0x015F) as u32)?,
            0x019F => 'Œ',
            0x01A0 => 'œ',
            0x01AB => '!',
            0x01AC => '?',
            0x01AD => ',',
            0x01AE => '.',
            0x01B1 => '/',
            0x01B3 => '\'',
            0x01BB | 0x01BC => continue, // ♂ ♀
            0x01BD => '+',
            0x01BE => '-',
            0x01C4 => ':',
            0x01DE => ' ',
            _ => return None,
        };
        out.push(c);
    }
    let out = out.trim().to_string();
    (!out.is_empty()).then(|| shown_name(&out))
}

/// Generation 5's letters: UTF-16 (PKHeX `StringConverter5`); plain Latin letters only, ♂ and ♀ left out.
fn g5_name(b: &[u8]) -> Option<String> {
    let mut out = String::new();
    for w in b.chunks(2) {
        let v = u16::from_le_bytes([w[0], w[1]]);
        match v {
            0xFFFF | 0 => break,
            0x2640 | 0x2642 | 0xE08E | 0xE08F => continue,
            0x20..=0x7E | 0xA0..=0x17F => out.push(char::from_u32(v as u32)?),
            _ => return None,
        }
    }
    let out = out.trim().to_string();
    (!out.is_empty()).then(|| shown_name(&out))
}

const SECTOR: usize = 0x1000;
const SECTOR_DATA: usize = 0xF80;
const SECTORS: usize = 14;

/// Ruby, Sapphire, Emerald, FireRed and LeafGreen: two copies of 14 sectors of 4 KiB, each with its own checksum;
/// the newer whole copy counts, as in the game.
fn gen3_with_card(s: &[u8], kind: Kind) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>) {
    // The half-size file some emulators write for a 64 KiB flash has one copy.
    if s.len() < SECTORS * SECTOR {
        return (None, None);
    }
    let slots: Vec<(u32, Vec<&[u8]>)> = (0..2).filter_map(|slot| gen3_slot(s, slot)).collect();
    let Some((_, sectors)) = slots.iter().max_by(|a, b| newer(a.0, b.0)) else {
        return (None, None);
    };
    let small = sectors[0];
    let large: Vec<u8> = sectors[1..5].iter().flat_map(|d| d.iter().copied()).collect();
    let hours = u16le(small, 0x0E);
    let (minutes, seconds) = (small[0x10], small[0x11]);
    if minutes > 59 || seconds > 59 || hours > 999 {
        return (None, None);
    }
    let (count_at, flags, first_badge) = match kind {
        Emerald => (0x234, 0x1270, 0x867),
        RubySapphire => (0x234, 0x1220, 0x807),
        _ => (0x034, 0x0EE0, 0x820),
    };
    let count = u32le(&large, count_at) as usize;
    if count > 6 {
        return (None, None);
    }
    let mut lead = None;
    let mut team = Some(Vec::new());
    let mut members = Vec::new();
    for i in 0..count {
        let mon = &large[count_at + 4 + i * 100..count_at + 4 + (i + 1) * 100];
        // The team's pictures: every Pokémon's species, from its data the game keeps scrambled; one that fails the
        // Pokémon's own checksum leaves the whole row out.
        match (species(mon), &mut team) {
            (Some(sp), Some(t)) => t.push(sp),
            (None, t) => *t = None,
            _ => {}
        }
        let f = mon[0x13];
        // Bit 0: a bad egg; bit 1: a Pokémon is there; bit 2: an egg.
        if f & 1 != 0 || f & 2 == 0 {
            continue;
        }
        if f & 4 != 0 {
            members.push(crate::case_knows_card::PartyMember {
                name: "Egg".into(),
                level: 0,
                hp: None,
                is_egg: true,
                icon_index: Some(i),
            });
            continue;
        }
        let level = mon[0x54];
        if !(1..=100).contains(&level) {
            if lead.is_none() {
                return (None, None);
            }
            continue;
        }
        let cur_hp = u16le(mon, 0x56);
        let max_hp = u16le(mon, 0x58);
        let hp = ((1..=999).contains(&max_hp) && cur_hp <= max_hp).then_some((cur_hp, max_hp));
        let name = gba_name(&mon[0x08..0x12]);
        if lead.is_none() {
            lead = Some(name.clone().map(|n| (n, level)));
        }
        if let Some(name) = name {
            members.push(crate::case_knows_card::PartyMember { name, level, hp, is_egg: false, icon_index: Some(i) });
        }
    }
    let lead = lead.flatten();
    let won = (0..8u8).filter(|i| {
        let flag = first_badge + *i as usize;
        large[flags + flag / 8] & (1 << (flag % 8)) != 0
    });
    let bits = won.fold(0u8, |b, i| b | 1 << i);
    let progress = Progress::Pokemon { badges: bits.count_ones() as u8, lead, hours, minutes, art: TeamArt { team: team.unwrap_or_default(), badges: bits } };
    let pokedex = crate::case_knows_card::count_bits(&small[0x28..0x5C], 386);
    let card = crate::case_knows_card::pokemon_card(&progress, members, bits as u16, 8, Some((pokedex, 386)), None);
    (Some(progress), Some(card))
}

/// The highest species number of the GBA games (412 is the egg).
const LAST_SPECIES: u16 = 412;

/// A party Pokémon's species: its 48 bytes of data are scrambled with its personality and trainer number and stored in
/// one of 24 orders; the growth part comes first with the species. None when the Pokémon's own checksum (the sum of the
/// unscrambled words) doesn't match, or the number is none a game has.
fn species(mon: &[u8]) -> Option<u16> {
    let key = u32le(mon, 0) ^ u32le(mon, 4);
    let mut data = [0u8; 48];
    for w in 0..12 {
        data[w * 4..w * 4 + 4].copy_from_slice(&(u32le(mon, 0x20 + w * 4) ^ key).to_le_bytes());
    }
    let sum = (0..24).fold(0u16, |a, i| a.wrapping_add(u16le(&data, i * 2)));
    if sum != u16le(mon, 0x1C) {
        return None;
    }
    // Where the growth part (G) is among growth, attacks, EVs and misc in each of the 24 orders (`GetSubstruct`).
    const ORDERS: [&[u8; 4]; 24] = [
        b"GAEM", b"GAME", b"GEAM", b"GEMA", b"GMAE", b"GMEA", b"AGEM", b"AGME", b"AEGM", b"AEMG", b"AMGE", b"AMEG", b"EGAM", b"EGMA", b"EAGM",
        b"EAMG", b"EMGA", b"EMAG", b"MGAE", b"MGEA", b"MAGE", b"MAEG", b"MEGA", b"MEAG",
    ];
    let at = ORDERS[(u32le(mon, 0) % 24) as usize].iter().position(|c| *c == b'G')? * 12;
    let sp = u16le(&data, at);
    (1..=LAST_SPECIES).contains(&sp).then_some(sp)
}

/// The newer of two save counters, as the game decides (a fresh flash's 0xFFFFFFFF is the oldest).
fn newer(a: u32, b: u32) -> std::cmp::Ordering {
    match (a, b) {
        (u32::MAX, x) if x != u32::MAX - 1 => std::cmp::Ordering::Less,
        (x, u32::MAX) if x != u32::MAX - 1 => std::cmp::Ordering::Greater,
        _ => a.cmp(&b),
    }
}

/// One copy of a GBA Pokémon save: its counter and its 14 sectors' data in order of their numbers, or None when one
/// is missing, doubled, unsigned or fails its checksum.
fn gen3_slot(s: &[u8], slot: usize) -> Option<(u32, Vec<&[u8]>)> {
    let mut by_id: Vec<Option<&[u8]>> = vec![None; SECTORS];
    let mut counter = None;
    for k in 0..SECTORS {
        // A file of one copy (64 KiB) has no second one: none, not past the end.
        let sector = s.get((slot * SECTORS + k) * SECTOR..(slot * SECTORS + k + 1) * SECTOR)?;
        let id = u16le(sector, 0xFF4) as usize;
        if id >= SECTORS || by_id[id].is_some() || u32le(sector, 0xFF8) != 0x0801_2025 {
            return None;
        }
        let data = &sector[..SECTOR_DATA];
        let sum = (0..SECTOR_DATA / 4).fold(0u32, |a, w| a.wrapping_add(u32le(data, w * 4)));
        if (sum as u16).wrapping_add((sum >> 16) as u16) != u16le(sector, 0xFF6) {
            return None;
        }
        let c = u32le(sector, 0xFFC);
        if counter.is_some_and(|x| x != c) {
            return None;
        }
        counter = Some(c);
        by_id[id] = Some(data);
    }
    Some((counter?, by_id.into_iter().collect::<Option<Vec<_>>>()?))
}

/// Super Metroid: three files of 0x65C bytes at 0x10, 0x66C, 0xCC8, each with its sum and that sum's complement twice;
/// the file chosen last on the file select at 0x1FEC (its complement at 0x1FEE).
fn super_metroid_with_card(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>, Memory) {
    const SIZE: usize = 0x65C;
    const AT: [usize; 3] = [0x10, 0x66C, 0xCC8];
    if s.len() < 0x2000 {
        return (None, None, Memory::default());
    }
    let valid: Vec<(usize, u32)> = (0..3)
        .filter(|&i| {
            let f = &s[AT[i]..AT[i] + SIZE];
            let sum = (0..SIZE / 2).fold(0u16, |a, w| a.wrapping_add(u16le(f, w * 2)));
            (sum == u16le(s, 2 * i) && !sum == u16le(s, 8 + 2 * i)) || (sum == u16le(s, 0x1FF0 + 2 * i) && !sum == u16le(s, 0x1FF8 + 2 * i))
        })
        .map(|i| (i, print(&s[AT[i]..AT[i] + SIZE])))
        .collect();
    let mut memory = pick(&valid, 3, before);
    let chosen = u16le(s, 0x1FEC) as usize;
    if chosen < 3 && chosen as u16 & u16le(s, 0x1FEE) == 0 && memory.prints[chosen] != 0 {
        memory.current = Some(chosen);
    }
    let Some(idx) = memory.current else { return (None, None, memory) };
    let f = &s[AT[idx]..AT[idx] + SIZE];
    // The file starts with Samus's data from $7E:09A2 on.
    let at = |ram: usize| u16le(f, ram - 0x09A2);
    let (energy, reserve, missiles, supers, bombs) = (at(0x09C4), at(0x09D4), at(0x09C8), at(0x09CC), at(0x09D0));
    let (hours, minutes) = (at(0x09E0), at(0x09DE));
    if !(99..=1499).contains(&energy) || reserve > 400 || missiles > 230 || supers > 50 || bombs > 50 || minutes > 59 || hours > 99 {
        return (None, None, memory);
    }
    // The ending's sum (`$8B:E627`): tanks by their step, then each of the 11 items and 5 beams.
    const ITEMS: u16 = 0x0001 | 0x0020 | 0x0004 | 0x1000 | 0x0002 | 0x0008 | 0x0100 | 0x0200 | 0x2000 | 0x4000 | 0x8000;
    const BEAMS: u16 = 0x0001 | 0x0002 | 0x0004 | 0x0008 | 0x1000;
    let items_bits = at(0x09A4);
    let beams_bits = at(0x09A8);
    let percent = energy / 100 + reserve / 100 + missiles / 5 + supers / 5 + bombs / 5 + (items_bits & ITEMS).count_ones() as u16 + (beams_bits & BEAMS).count_ones() as u16;
    if percent > 100 {
        return (None, None, memory);
    }
    let progress = Progress::Items { percent: percent as u8, hours, minutes: minutes as u8 };
    let slot_label = (valid.len() > 1).then(|| format!("File {}", idx + 1));
    let card = crate::case_knows_card::super_metroid_card(&progress, slot_label, percent as u8, hours, minutes as u8, energy, missiles, supers, bombs, items_bits, beams_bits);
    (Some(progress), Some(card), memory)
}

/// Metroid: Zero Mission (the metroidret decomp, `struct Sram`; offsets from its headers laid out as the game's compiler
/// does, every struct on 4 bytes, which puts "Planet Zebes... " at 79 and " - Samus Aran - " at 592 of a file, as in a
/// save the game itself wrote, 15.11.): three files of 4640 bytes from 128 on and a copy of each from 14048 on, each a sum
/// of its 32-bit words (taken with the sum's own words as 0 and ~0, so a whole file's words add up to the stored sum) and
/// the sum's complement; the file saved last in a record at 28032 (marked 0x1E, its 16-bit words adding up to its sum).
fn zero_mission_with_card(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>, Memory) {
    const SIZE: usize = 4640;
    const AT: usize = 128;
    const COPIES: usize = 14048;
    const LAST: usize = 28032;
    if s.len() < LAST + 64 {
        return (None, None, Memory::default());
    }
    let file = |i: usize| -> Option<&[u8]> {
        [AT + i * SIZE, COPIES + i * SIZE].into_iter().map(|at| &s[at..at + SIZE]).find(|f| {
            let sum = (0..SIZE / 4).fold(0u32, |a, w| a.wrapping_add(u32le(f, w * 4)));
            &f[..16] == b"ZERO_MISSION_010" && sum == u32le(f, 16) && !sum == u32le(f, 20)
        })
    };
    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| file(i).map(|f| (i, print(f)))).collect();
    let mut memory = pick(&valid, 3, before);
    let rec = &s[LAST..LAST + 64];
    let rec_sum = (0..32).fold(0u16, |a, w| a.wrapping_add(u16le(rec, w * 2)));
    let last = rec[22] as usize;
    if rec[0] == 0x1E && rec_sum == u16le(rec, 2) && !rec_sum == u16le(rec, 4) && last < 3 && memory.prints[last] != 0 {
        memory.current = Some(last);
    }
    let Some(idx) = memory.current else { return (None, None, memory) };
    let Some(f) = file(idx) else { return (None, None, memory) };
    // Samus's equipment at 412: the most of each, then beams and bombs, suit and misc; the clock at 508.
    let e = &f[412..432];
    let (energy, missiles, supers, bombs) = (u16le(e, 0), u16le(e, 2), e[4] as u16, e[5] as u16);
    let (beams, suit) = (e[12], e[14]);
    let difficulty = f[60];
    let (hours, minutes) = (f[508] as u16, f[509]);
    // What a tank adds on Easy, Normal, Hard (`sTankIncreaseAmount`).
    let Some(&(te, tm, ts, tp)) = [(100, 5, 2, 2), (100, 5, 2, 2), (50, 2, 1, 1)].get(difficulty as usize) else { return (None, None, memory) };
    if energy < 99 || minutes > 59 {
        return (None, None, memory);
    }
    // The ending's count (`ChozodiaEscapeGetItemCountAndEndingNumber`): tanks, then 8 suit and misc bits, 5 beam bits and
    // the bombs' bit.
    let e_tanks = (energy - 99) / te;
    let percent = e_tanks + missiles / tm + supers / ts + bombs / tp + suit.count_ones() as u16 + (beams & 0x1F).count_ones() as u16 + (beams >> 7) as u16;
    if percent > 100 {
        return (None, None, memory);
    }
    let progress = Progress::Items { percent: percent as u8, hours, minutes };
    let slot_label = (valid.len() > 1).then(|| format!("File {}", idx + 1));
    let card = crate::case_knows_card::zero_mission_card(&progress, slot_label, percent as u8, hours, minutes, difficulty, e_tanks, missiles, supers, bombs, beams, suit);
    (Some(progress), Some(card), memory)
}

/// Metroid Fusion (metroidret/mf `sSaveDataSramPointers`, `struct Equipment`, the ending's count; the rest from saves the
/// game wrote, 17.11.): three files of 0x1200 bytes from 0x200 on, each followed by its copy (A at 0x200 and 0x1400, B
/// at 0x2600 and 0x3800, C at 0x4A00 and 0x5C00), each "MetroidEpisode4A" and its 32-bit words adding up to the sum at
/// 16, with the sum's complement at 20, as in Zero Mission; the file chosen last in the same kind of record at 0x7000
/// ("SELECTSAVENUMBER", the file at 22). Samus's equipment (`struct Equipment`) at 0xC4, the clock at 0xE4. The share is
/// the ending's: tanks only, energy over 99 by 100, missiles over 10 by 5, power bombs over 10 by 2, at most 100. A file
/// the game made at a new start and never saved holds no equipment and says nothing.
fn metroid_fusion(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Memory) {
    const SIZE: usize = 0x1200;
    const AT: usize = 0x200;
    const LAST: usize = 0x7000;
    if s.len() < LAST + 64 {
        return (None, Memory::default());
    }
    let file = |i: usize| -> Option<&[u8]> {
        [AT + 2 * i * SIZE, AT + (2 * i + 1) * SIZE].into_iter().map(|at| &s[at..at + SIZE]).find(|f| {
            let sum = (0..SIZE / 4).fold(0u32, |a, w| a.wrapping_add(u32le(f, w * 4)));
            &f[..16] == b"MetroidEpisode4A" && sum == u32le(f, 16) && !sum == u32le(f, 20)
        })
    };
    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| file(i).map(|f| (i, print(f)))).collect();
    let mut memory = pick(&valid, 3, before);
    let rec = &s[LAST..LAST + 64];
    let rec_sum = (0..32).fold(0u16, |a, w| a.wrapping_add(u16le(rec, w * 2)));
    let last = rec[22] as usize;
    if rec[0] == 0x1E && rec_sum == u16le(rec, 2) && !rec_sum == u16le(rec, 4) && &rec[6..22] == b"SELECTSAVENUMBER" && last < 3 && memory.prints[last] != 0 {
        memory.current = Some(last);
    }
    let Some(f) = memory.current.and_then(file) else { return (None, memory) };
    let e = &f[0xC4..0xD0];
    let (max_energy, max_missiles, max_power_bombs) = (u16le(e, 2), u16le(e, 6), e[9] as u16);
    let (hours, minutes) = (f[0xE4] as u16, f[0xE5]);
    if max_energy < 99 || minutes > 59 {
        return (None, memory);
    }
    let percent = ((max_energy - 99) / 100 + max_missiles.saturating_sub(10) / 5 + max_power_bombs.saturating_sub(10) / 2).min(100);
    (Some(Progress::Items { percent: percent as u8, hours, minutes }), memory)
}

/// GoldenEye 007's missions in the order the save counts them (`LEVEL_SOLO_SEQUENCE`): the chapter, the part, a name.
const GOLDENEYE_MISSIONS: [(u8, &str, &str); 20] = [
    (1, "i", "Dam"),
    (1, "ii", "Facility"),
    (1, "iii", "Runway"),
    (2, "i", "Surface"),
    (2, "ii", "Bunker"),
    (3, "i", "Silo"),
    (4, "i", "Frigate"),
    (5, "i", "Surface"),
    (5, "ii", "Bunker"),
    (6, "i", "Statue"),
    (6, "ii", "Archives"),
    (6, "iii", "Streets"),
    (6, "iv", "Depot"),
    (6, "v", "Train"),
    (7, "i", "Jungle"),
    (7, "ii", "Control"),
    (7, "iii", "Caverns"),
    (7, "iv", "Cradle"),
    (8, "i", "Aztec"),
    (9, "i", "Egyptian"),
];

/// GoldenEye 007 (n64decomp/007 `file2.c`, `front.c`): a 32-byte block at the EEPROM's start, then five saves of 0x60
/// bytes from 0x20, each Rare's two sums (big-endian, type A) over its bytes from 8 to its end; byte 8 holds the folder
/// (bits 0-2), the save's turn (3-4) and "free" (7); a folder whose two saves are both good uses the one whose turn
/// follows the other's. Byte 9 bit 0 opens 007; from 0x12 the best times, 10 bits each, high bit first, at bit
/// (difficulty × 20 + mission) × 10 for Agent, Secret Agent and 00 Agent, 0 for not done. The folder select names the
/// hardest difficulty done and the furthest mission done at it ("Mission 2.i"), or "007" alone once that is open (by
/// the bit or every mission done at 00 Agent). Which folder was played last isn't kept: the one that changed.
fn goldeneye(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Memory) {
    const AT: usize = 0x20;
    const SIZE: usize = 0x60;
    if s.len() < AT + 5 * SIZE {
        return (None, Memory::default());
    }
    let good = |i: usize| -> Option<&[u8]> {
        let f = &s[AT + i * SIZE..AT + (i + 1) * SIZE];
        let (a, b) = rare_sums(&f[8..]);
        (u32::from_be_bytes([f[0], f[1], f[2], f[3]]) == a && u32::from_be_bytes([f[4], f[5], f[6], f[7]]) == b && f[8] & 0x80 == 0).then_some(f)
    };
    let mut folders: [Option<&[u8]>; 4] = [None; 4];
    for i in 0..5 {
        let Some(f) = good(i) else { continue };
        let folder = (f[8] & 7) as usize;
        if folder >= 4 {
            continue;
        }
        match folders[folder] {
            None => folders[folder] = Some(f),
            Some(old) if (f[8] >> 3 & 3) == ((old[8] >> 3 & 3) + 1) % 4 => folders[folder] = Some(f),
            Some(_) => {}
        }
    }
    let time = |f: &[u8], difficulty: usize, mission: usize| -> u16 {
        let at = (difficulty * 20 + mission) * 10;
        (0..10).fold(0u16, |v, k| v << 1 | (f[0x12 + (at + k) / 8] >> (7 - (at + k) % 8) & 1) as u16)
    };
    let done = |f: &[u8]| -> Option<(usize, usize)> { (0..3).rev().find_map(|d| (0..20).rev().find(|&m| time(f, d, m) != 0).map(|m| (d, m))) };
    let valid: Vec<(usize, u32)> = (0..4).filter_map(|i| folders[i].filter(|f| done(f).is_some() || f[9] & 1 != 0).map(|f| (i, print(f)))).collect();
    let memory = pick(&valid, 4, before);
    let Some(f) = memory.current.and_then(|i| folders[i]) else { return (None, memory) };
    if f[9] & 1 != 0 || (0..20).all(|m| time(f, 2, m) != 0) {
        return (Some(Progress::Mission { mission: None, difficulty: "007" }), memory);
    }
    let Some((difficulty, mission)) = done(f) else { return (None, memory) };
    let (chapter, part, name) = GOLDENEYE_MISSIONS[mission];
    let difficulty = ["Agent", "Secret Agent", "00 Agent"][difficulty];
    (Some(Progress::Mission { mission: Some(format!("Mission {}: {name}", format_args!("{chapter}.{part}"))), difficulty }), memory)
}

/// Super Mario World: three files of 143 bytes at 0, 0x8F, 0x11E and a copy of each 0x1AD further on, used when the
/// first fails its sum (bytes plus the stored word make 0x5A5A, `VerifySaveFile`). The exits at byte 0x8C. In Super
/// Mario All-Stars + Super Mario World the cartridge keeps four files (A to D) from 0x1000 with the copies 0x23C on, and
/// the file chosen last at 0x0E (0 to 3; the file select's cursor starts there), as saves the game wrote show (15.11.).
fn mario_world_with_card(s: &[u8], (base, copy, files): (usize, usize, usize), before: Option<&Memory>) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>, Memory) {
    const SIZE: usize = 0x8F;
    if s.len() < (base + 0x800).max(base + copy + files * SIZE) {
        return (None, None, Memory::default());
    }
    let file = |i: usize| -> Option<&[u8]> {
        [base + i * SIZE, base + i * SIZE + copy].into_iter().map(|at| &s[at..at + SIZE]).find(|f| {
            let sum = f[..SIZE - 2].iter().fold(u16le(f, SIZE - 2), |a, b| a.wrapping_add(*b as u16));
            sum == 0x5A5A
        })
    };
    let valid: Vec<(usize, u32)> = (0..files).filter_map(|i| file(i).map(|f| (i, print(f)))).collect();
    let mut memory = pick(&valid, files, before);
    if files == 4 && (s[0x0E] as usize) < 4 && memory.prints[s[0x0E] as usize] != 0 {
        memory.current = Some(s[0x0E] as usize);
    }
    let Some(idx) = memory.current else { return (None, None, memory) };
    let Some(f) = file(idx) else { return (None, None, memory) };
    let done = f[0x8C];
    if done > 96 {
        return (None, None, memory);
    }
    let progress = Progress::Exits { done, of: 96 };
    let slot_label = (valid.len() > 1).then(|| format!("File {}", idx + 1));
    let card = crate::case_knows_card::mario_world_card(&progress, slot_label, f);
    (Some(progress), Some(card), memory)
}

/// Super Mario 64 (n64decomp/sm64, `struct SaveBuffer`): the EEPROM's first 512 bytes (also the first part of
/// mupen64plus's `.srm`), four files of 56 bytes with two copies each, big-endian; a copy is good when it ends in the
/// magic "DA" and the sum of its bytes before the checksum. Stars: 7 bits per course (25) and the castle's secret ones
/// in bits 24-30 of the flags, as `save_file_get_total_star_count` counts them.
fn mario_64_with_card(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>, Memory) {
    const SIZE: usize = 56;
    if s.len() < 512 {
        return (None, None, Memory::default());
    }
    let file = |i: usize| -> Option<&[u8]> {
        [2 * i, 2 * i + 1].into_iter().map(|c| &s[c * SIZE..(c + 1) * SIZE]).find(|f| {
            let sum = f[..SIZE - 2].iter().fold(0u16, |a, b| a.wrapping_add(*b as u16));
            f[52..54] == *b"DA" && u16::from_be_bytes([f[54], f[55]]) == sum && f[11] & 1 != 0
        })
    };
    let valid: Vec<(usize, u32)> = (0..4).filter_map(|i| file(i).map(|f| (i, print(f)))).collect();
    let memory = pick(&valid, 4, before);
    let Some(idx) = memory.current else { return (None, None, memory) };
    let Some(f) = file(idx) else { return (None, None, memory) };
    let flags = u32::from_be_bytes([f[8], f[9], f[10], f[11]]);
    let stars = ((flags >> 24) & 0x7F).count_ones() + f[12..37].iter().map(|c| (c & 0x7F).count_ones()).sum::<u32>();
    if stars > 120 {
        return (None, None, memory);
    }
    let progress = Progress::Stars { done: stars as u8, of: 120 };
    let slot_label = (valid.len() > 1).then(|| format!("File {}", idx + 1));
    let card = crate::case_knows_card::mario_64_card(&progress, slot_label, f, stars as u8);
    (Some(progress), Some(card), memory)
}

/// Ocarina of Time (zeldaret/oot, `include/save.h`, `z_sram.c`): the SRAM (in mupen64plus's `.srm` from 0x20800; a
/// `.sra` alone), three slots of 0x1450 bytes from 0x20 on and their backups after them, each `Save` starting with its
/// big-endian data: "ZELDAZ" at 0x1C, the 16-bit words up to 0x1354 adding up (the sum's own word counted as 0) to the
/// sum at 0x1352. Heart containers 0x2E (16 a heart), quest items 0xA4 (medallions bits 0-5, stones 18-20).
fn ocarina_with_card(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>, Memory) {
    const SLOT: usize = 0x1450;
    const SAVE: usize = 0x1354;
    // The SRAM alone (0x8000) or inside mupen64plus's file; some emulators keep its 32-bit words the other way round.
    let sram: Vec<u8> = match s.len() {
        n if n >= 0x28800 => s[0x20800..0x28800].to_vec(),
        n if n >= 0x8000 => s[..0x8000].to_vec(),
        _ => return (None, None, Memory::default()),
    };
    let flipped: Vec<u8> = sram.chunks(4).flat_map(|w| w.iter().rev().copied()).collect();
    let sram = if sram[0x20 + 0x1C..0x20 + 0x22] != *b"ZELDAZ" && flipped.windows(6).any(|w| w == b"ZELDAZ") { flipped } else { sram };
    let file = |i: usize| -> Option<&[u8]> {
        [0x20 + i * SLOT, 0x20 + (i + 3) * SLOT].into_iter().map(|at| &sram[at..at + SAVE]).find(|f| {
            let sum = (0..SAVE / 2).filter(|w| w * 2 != 0x1352).fold(0u16, |a, w| a.wrapping_add(u16::from_be_bytes([f[w * 2], f[w * 2 + 1]])));
            f[0x1C..0x22] == *b"ZELDAZ" && sum == u16::from_be_bytes([f[0x1352], f[0x1353]])
        })
    };
    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| file(i).map(|f| (i, print(f)))).collect();
    let memory = pick(&valid, 3, before);
    let Some(idx) = memory.current else { return (None, None, memory) };
    let Some(f) = file(idx) else { return (None, None, memory) };
    let health = i16::from_be_bytes([f[0x2E], f[0x2F]]);
    let quest = u32::from_be_bytes([f[0xA4], f[0xA5], f[0xA6], f[0xA7]]);
    if health % 16 != 0 || !(48..=320).contains(&health) {
        return (None, None, memory);
    }
    let spirit = Progress::Spirit { stones: ((quest >> 18) & 7).count_ones() as u8, medallions: (quest & 0x3F).count_ones() as u8, hearts: (health / 16) as u8 };
    let slot_label = (valid.len() > 1).then(|| format!("File {}", idx + 1));
    let card = crate::case_knows_card::ocarina_card(&spirit, slot_label, f);
    (Some(spirit), Some(card), memory)
}

/// Paper Mario (pmret/papermario `fio.c`, `struct SaveData`, `SaveGlobals`): the flash (in mupen64plus's `.srm` from
/// 0x28800, or a `.fla`), six saves of 0x1380 bytes at 16 KiB steps and the globals at the 7th and 8th, big-endian. A
/// save is good with its "Mario Story 006", its two sums each other's complement and its 32-bit words adding up to
/// the first; the globals (the same checks over 0x80 bytes) name the file last chosen, and that file's newest save (by
/// its count) is read. What the file select shows is kept at 0x12EC: frames played (60 a second), spirits, level.
fn paper_mario(s: &[u8]) -> Option<Progress> {
    const PAGE: usize = 0x4000;
    let flash: Vec<u8> = match s.len() {
        n if n >= 0x48800 => s[0x28800..0x48800].to_vec(),
        n if n >= 0x20000 => s[..0x20000].to_vec(),
        _ => return None,
    };
    let flipped: Vec<u8> = flash.chunks(4).flat_map(|w| w.iter().rev().copied()).collect();
    let flash = if flash.starts_with(b"Mario Story 006") || !flipped.windows(15).any(|w| w == b"Mario Story 006") { flash } else { flipped };
    let be = |b: &[u8], at: usize| u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
    let good = |b: &[u8]| {
        let sum = (0..b.len() / 4).fold(0u32, |a, w| a.wrapping_add(be(b, w * 4)));
        &b[..16] == b"Mario Story 006\0" && be(b, 0x30) == !be(b, 0x34) && sum == be(b, 0x30)
    };
    let last = [6usize, 7].into_iter().map(|p| &flash[p * PAGE..p * PAGE + 0x80]).find(|g| good(g)).map(|g| be(g, 0x3C) as usize);
    let saves: Vec<&[u8]> = (0..6).map(|p| &flash[p * PAGE..p * PAGE + 0x1380]).filter(|f| good(f)).collect();
    // The chosen file's newest save; without good globals, the newest save of all.
    let f = saves.iter().filter(|f| last.is_none_or(|l| be(f, 0x38) as usize == l)).max_by_key(|f| be(f, 0x3C))?;
    let meta = &f[0x12EC..0x12EC + 0x18];
    // A file never played (its clock 0): the file menu says "First Play" and shows nothing else, nor does pocket-ui.
    if be(meta, 0) == 0 {
        return None;
    }
    let frames = be(meta, 0).min(100 * 216_000 - 1);
    let (rescued, level) = (meta[4], meta[6]);
    if rescued > 7 || !(1..=27).contains(&level) {
        return None;
    }
    Some(Progress::StarSpirits { rescued, level, hours: (frames / 216_000) as u16, minutes: ((frames / 3600) % 60) as u8 })
}

/// Mario Kart 64 (n64decomp/mk64 `include/save_data.h`, `save.c`): the EEPROM's Grand Prix points at 0x180, one byte
/// per class (50cc, 100cc, 150cc, Extra) with two bits per cup (3 a gold cup), the sound mode at 0x184, and two check
/// bytes at 0x186 (`compute_save_data_checksum_1`) and 0x187 (the first plus 90).
fn mario_kart_64(s: &[u8]) -> Option<Progress> {
    if s.len() < 512 {
        return None;
    }
    let info = &s[0x180..0x185];
    let c1 = info.iter().enumerate().fold(0u32, |a, (i, b)| a + (*b as u32 + 1) * (i as u32 + 1) + i as u32) as u8;
    if s[0x186] != c1 || s[0x187] != c1.wrapping_add(90) || info[4] > 2 {
        return None;
    }
    let gold = info[..4].iter().map(|b| (0..4).filter(|cup| (b >> (2 * cup)) & 3 == 3).count()).sum::<usize>();
    Some(Progress::GoldCups { done: gold as u8, of: 16 })
}

/// Star Fox 64 (sonicdcer/sf64 `include/sf64save.h`, `fox_save.c`): the EEPROM's save of 0x100 bytes and its backup,
/// each its data (0xFE) and a 16-bit check (`Save_Checksum`); one byte of flags per planet at the start. The flags are
/// C bit fields, laid out by the N64's compiler from the high bit down: normal clear 0x01, normal medal 0x02, played
/// 0x04, expert clear 0x08, expert medal 0x10. A medal without its clear, or a clear never played, can't be: then
/// nothing is shown.
fn star_fox_64(s: &[u8]) -> Option<Progress> {
    if s.len() < 512 {
        return None;
    }
    let check = |d: &[u8]| -> u16 {
        let mut c: u16 = 0;
        for &b in &d[..0xFE] {
            c ^= b as u16;
            c <<= 1;
            c = (c & 0xFE) | ((c >> 8) & 1);
        }
        (c & 0xFF) | 0x9500
    };
    let save = [&s[..0x100], &s[0x100..0x200]].into_iter().find(|d| u16::from_be_bytes([d[0xFE], d[0xFF]]) == check(d))?;
    let planets = &save[..16];
    let sound_ok = save[0x14] < 4 && save[0x15] <= 99 && save[0x16] <= 99 && save[0x17] <= 99;
    let consistent = planets.iter().all(|p| (p & 0x02 == 0 || p & 0x01 != 0) && (p & 0x10 == 0 || p & 0x08 != 0) && (p & 0x09 == 0 || p & 0x04 != 0));
    if !sound_ok || !consistent {
        return None;
    }
    let normal = planets.iter().filter(|p| *p & 0x02 != 0).count() as u8;
    let expert = planets.iter().filter(|p| *p & 0x10 != 0).count() as u8;
    Some(Progress::Medals { normal, expert })
}

/// Diddy Kong Racing (DavidSM64/Diddy-Kong-Racing `save_layout.h`, `save_data.c`): three files of 40 bytes at the
/// EEPROM's start, each a stream of bit fields, high bit first; the first 16 bits minus 5 minus the bytes after them
/// make 0 (`populate_settings_from_save_data`), else the file is new. After 68 bits of courses, 6 of Taj, 10 of trophies
/// and 12 of bosses, 7 bits count the golden balloons of all worlds.
fn diddy_kong_racing(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Memory) {
    if s.len() < 512 {
        return (None, Memory::default());
    }
    let file = |i: usize| -> Option<&[u8]> {
        let f = &s[i * 40..(i + 1) * 40];
        let sum = f[2..].iter().fold(u16::from_be_bytes([f[0], f[1]]).wrapping_sub(5), |a, b| a.wrapping_sub(*b as u16));
        (sum == 0 && f[2..].iter().any(|b| *b != 0)).then_some(f)
    };
    let bits = |f: &[u8], from: usize, n: usize| (from..from + n).fold(0u32, |v, b| v << 1 | ((f[b / 8] >> (7 - b % 8)) & 1) as u32);
    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| file(i).map(|f| (i, print(f)))).collect();
    let memory = pick(&valid, 3, before);
    let Some(f) = memory.current.and_then(file) else { return (None, memory) };
    let total = bits(f, 16 + 68 + 6 + 10 + 12, 7);
    let worlds: u32 = (1..6).map(|w| bits(f, 112 + 7 * w, 7)).sum();
    if total > 47 || worlds > total {
        return (None, memory);
    }
    (Some(Progress::Balloons { done: total as u8, of: 47 }), memory)
}

/// Rare's save checksum (bryc/rare-n64-chksm, the games' `glcrc_calcChecksum`): a 33-bit state stirred by every byte,
/// forwards then backwards, the two passes' results kept apart. Banjo-Kazooie stores them XORed, Banjo-Tooie side by side.
pub(crate) fn rare_sums(data: &[u8]) -> (u32, u32) {
    fn stir(state: &mut u64, b: u8, shift: u32) -> u32 {
        let s = state.wrapping_add((b as u64) << (shift & 15));
        let mixed = ((s >> 1 | s << 32) ^ ((s << 44) >> 32)) & 0x1_FFFF_FFFF;
        *state = mixed ^ ((mixed >> 20) & 0xFFF);
        *state as u32
    }
    let (mut state, mut shift) = (0x1_3108_B3C1u64, 0u32);
    let (mut forwards, mut backwards) = (0u32, 0u32);
    for &b in data {
        forwards ^= stir(&mut state, b, shift);
        shift += 7;
    }
    for &b in data.iter().rev() {
        backwards ^= stir(&mut state, b, shift);
        shift += 3;
    }
    (forwards, backwards)
}

/// Banjo-Kazooie (banjo.decomp/banjo-kazooie: `savedata_init`, `gameFile_8033CE40`, `gamenum`'s text in `gameSelect.c`;
/// the sum is Rare's): the EEPROM's first 480 bytes are four files of 0x78, each 0x11, the game it holds (1 to 3), then
/// the Jiggies' bits from 2 (Jiggy n in byte (n - 1) / 8, bit n & 7; 100 in the ten worlds), the honeycombs and Mumbo
/// tokens, the best notes of the nine note worlds as 7-bit fields of the big-endian u64 at 0x22 (Mumbo's Mountain in the
/// highest), the seconds spent in the eleven places as big-endian u16 from 0x2A, and the sum at 0x74. Saving a game
/// writes it to the spare file and wipes the old one, so the files move about; the game select counts the first good
/// file of each game, and so does this. Which game was played last isn't kept: the one whose file changed.
fn banjo_kazooie(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Memory) {
    const SIZE: usize = 0x78;
    if s.len() < 512 {
        return (None, Memory::default());
    }
    let mut games: [Option<&[u8]>; 3] = [None; 3];
    for i in 0..4 {
        let f = &s[i * SIZE..(i + 1) * SIZE];
        let (a, b) = rare_sums(&f[..0x74]);
        let game = f[1] as usize;
        if f[0] == 0x11 && (1..=3).contains(&game) && a ^ b == u32::from_be_bytes([f[0x74], f[0x75], f[0x76], f[0x77]]) && games[game - 1].is_none() {
            games[game - 1] = Some(f);
        }
    }
    let valid: Vec<(usize, u32)> = (0..3).filter_map(|g| games[g].map(|f| (g, print(f)))).collect();
    let memory = pick(&valid, 3, before);
    let Some(f) = memory.current.and_then(|g| games[g]) else { return (None, memory) };
    let jiggies = (1..=100usize).filter(|n| f[2 + (n - 1) / 8] >> (n & 7) & 1 != 0).count() as u8;
    let notes_field = u64::from_be_bytes(f[0x22..0x2A].try_into().unwrap());
    let notes: Vec<u16> = (0..9).map(|w| (notes_field >> (7 * w) & 0x7F) as u16).collect();
    let seconds: u32 = (0..11).map(|p| u16::from_be_bytes([f[0x2A + 2 * p], f[0x2B + 2 * p]]) as u32).sum();
    // A world has 100 notes; the top bit of the field is never set.
    if notes.iter().any(|n| *n > 100) || notes_field >> 63 != 0 {
        return (None, memory);
    }
    let progress = Progress::Jiggies { done: jiggies, of: 100, notes: notes.iter().sum(), hours: (seconds / 3600) as u16, minutes: (seconds / 60 % 60) as u8 };
    (Some(progress), memory)
}

/// Final Fantasy III (USA), the sixth (everything8215/ff6 `save.asm`, Data Crystal's RAM map): three slots of 0xA00
/// bytes, each a copy of the game's $7E:1600 on, whose bytes up to 0x9FD add up (16 bits) to the word at 0x9FE; the
/// slot chosen last at 0x1FF0 (1 to 3). In a slot: 16 characters of 0x25 bytes (name at +2, level at +8), from 0x250
/// one byte each (party in bits 0-2, battle row in bits 3-4, 0x40 in the party at all), the active party at 0x46D, the
/// play time at 0x263. The leader is who the save screen shows: of the active party's characters, the one in the first
/// row (`InitCharProp`, menu_init.asm; checked in saves the game wrote after a change of order, 15.11.).
fn final_fantasy_6_with_card(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>, Memory) {
    const SIZE: usize = 0xA00;
    if s.len() < 0x2000 {
        return (None, None, Memory::default());
    }
    let file = |i: usize| -> Option<&[u8]> {
        let f = &s[i * SIZE..(i + 1) * SIZE];
        let sum = f[..0x9FE].iter().fold(0u16, |a, b| a.wrapping_add(*b as u16));
        (sum == u16le(f, 0x9FE) && f.iter().any(|b| *b != f[0])).then_some(f)
    };
    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| file(i).map(|f| (i, print(f)))).collect();
    let mut memory = pick(&valid, 3, before);
    let chosen = s[0x1FF0] as usize;
    if (1..=3).contains(&chosen) && memory.prints[chosen - 1] != 0 {
        memory.current = Some(chosen - 1);
    }
    let Some(idx) = memory.current else { return (None, None, memory) };
    let Some(f) = file(idx) else { return (None, None, memory) };
    let (hours, minutes) = (f[0x263] as u16, f[0x264]);
    if minutes > 59 || f[0x265] > 59 {
        return (None, None, memory);
    }
    // Active party members sorted by battle row (bits 3-4); first row is the leader.
    let party = f[0x46D] & 7;
    let mut active: Vec<usize> = (0..16usize).filter(|c| party != 0 && f[0x250 + c] & 0x40 != 0 && f[0x250 + c] & 7 == party).collect();
    active.sort_by_key(|&c| (f[0x250 + c] >> 3) & 3);
    let lead = active.first().and_then(|&c| {
        let ch = &f[c * 0x25..(c + 1) * 0x25];
        let level = ch[8];
        let name = ff6_name(&ch[2..8])?;
        (1..=99).contains(&level).then_some((name, level))
    });
    let mut members = Vec::new();
    for c in active.into_iter().take(4) {
        let ch = &f[c * 0x25..(c + 1) * 0x25];
        let level = ch[8];
        let Some(name) = ff6_name(&ch[2..8]) else { continue };
        if !(1..=99).contains(&level) {
            continue;
        }
        let cur_hp = u16le(ch, 9);
        let max_hp = u16le(ch, 11) & 0x3FFF;
        let hp = ((1..=9999).contains(&max_hp) && cur_hp <= max_hp).then_some((cur_hp, max_hp));
        members.push(crate::case_knows_card::PartyMember { name, level, hp, is_egg: false, icon_index: None });
    }
    let progress = Progress::Hero { lead, hours, minutes };
    let mut stats = Vec::new();
    let gil = f[0x260] as u32 | ((f[0x261] as u32) << 8) | ((f[0x262] as u32) << 16);
    if gil <= 9_999_999 && gil > 0 {
        stats.push(("Gil", crate::case_knows_card::format_thousands(gil)));
    }
    if f[0x46C] & !0x07 == 0 {
        let espers = crate::case_knows_card::count_bits(&f[0x469..0x46D], 27);
        if espers > 0 {
            stats.push(("Espers", format!("{espers}/27")));
        }
    }
    let slot_label = (valid.len() > 1).then(|| format!("File {}", idx + 1));
    let card = crate::case_knows_card::rpg_party_card(&progress, slot_label, Some((hours, minutes)), members, stats);
    (Some(progress), Some(card), memory)
}

/// EarthBound (Herringway/ebsrc `include/structs.asm`, `system/saves/`): six blocks of 1280 bytes, a file in two
/// (blocks 2n and 2n+1, the second a copy), each starting with "HAL Laboratory, inc.", a 16-bit sum of the bytes from
/// 32 on (at 28) and the XOR of their 16-bit words (at 30); the game writes the header into all six at its first start,
/// so a file is there when it holds more than that. From 32 the game state (the party's character numbers at +122, 1 to
/// 4 the four friends), from 505 the characters, 95 bytes each: name (5, ended by 0), level (+5) (checked in a save the
/// game wrote, 15.11.).
fn earthbound_with_card(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>, Memory) {
    const SIZE: usize = 1280;
    if s.len() < 6 * SIZE {
        return (None, None, Memory::default());
    }
    let good = |b: &[u8]| {
        let sum = b[32..].iter().fold(0u16, |a, x| a.wrapping_add(*x as u16));
        let xor = (32..SIZE).step_by(2).fold(0u16, |a, w| a ^ u16le(b, w));
        // The game writes the header into all six blocks at its first start, the empty ones with nothing after it.
        b.starts_with(b"HAL Laboratory, inc.") && sum == u16le(b, 28) && xor == u16le(b, 30) && b[32..].iter().any(|x| *x != 0)
    };
    let file = |i: usize| -> Option<&[u8]> { [2 * i, 2 * i + 1].into_iter().map(|k| &s[k * SIZE..(k + 1) * SIZE]).find(|b| good(b)) };
    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| file(i).map(|f| (i, print(f)))).collect();
    let memory = pick(&valid, 3, before);
    let Some(idx) = memory.current else { return (None, None, memory) };
    let Some(f) = file(idx) else { return (None, None, memory) };
    let party = &f[32 + 122..32 + 128];
    let leader = party[0] as usize;
    if !(1..=4).contains(&leader) {
        return (None, None, memory);
    }
    let ch = &f[505 + (leader - 1) * 95..505 + leader * 95];
    let level = ch[5];
    let Some(name) = earthbound_name(&ch[..5]) else { return (None, None, memory) };
    if !(1..=99).contains(&level) {
        return (None, None, memory);
    }
    let friends = party[1..].iter().filter(|c| (1..=4).contains(*c)).count() as u8;
    let progress = Progress::Party { lead: (name, level), friends };
    let mut members = Vec::new();
    for &id in party.iter().take(4) {
        if !(1..=4).contains(&id) {
            continue;
        }
        let c = &f[505 + (id as usize - 1) * 95..505 + id as usize * 95];
        let lvl = c[5];
        let Some(nm) = earthbound_name(&c[..5]) else { continue };
        if !(1..=99).contains(&lvl) {
            continue;
        }
        let max_hp = u16le(c, 0x0A);
        let cur_hp = u16le(c, 0x43);
        let hp = ((1..=999).contains(&max_hp) && cur_hp <= max_hp && cur_hp > 0).then_some((cur_hp, max_hp));
        members.push(crate::case_knows_card::PartyMember { name: nm, level: lvl, hp, is_egg: false, icon_index: None });
    }
    let mut stats = Vec::new();
    let cash = u32le(f, 32 + 0x1A);
    let atm = u32le(f, 32 + 0x1E);
    if cash <= 99_999 && cash > 0 {
        stats.push(("Cash", format!("${}", crate::case_knows_card::format_thousands(cash))));
    }
    if atm <= 9_999_999 && atm > 0 {
        stats.push(("ATM", format!("${}", crate::case_knows_card::format_thousands(atm))));
    }
    let slot_label = (valid.len() > 1).then(|| format!("File {}", idx + 1));
    let card = crate::case_knows_card::rpg_party_card(&progress, slot_label, None, members, stats);
    (Some(progress), Some(card), memory)
}

/// A name in EarthBound's letters (USA: A-Z from 0x71, a-z from 0x91, as its own name table has "Ness" and "Paula"),
/// 0 the end; None for any other byte.
fn earthbound_name(bytes: &[u8]) -> Option<String> {
    let mut out = String::new();
    for &b in bytes {
        let c = match b {
            0 => break,
            0x71..=0x8A => (b'A' + (b - 0x71)) as char,
            0x91..=0xAA => (b'a' + (b - 0x91)) as char,
            _ => return None,
        };
        out.push(c);
    }
    (!out.is_empty()).then_some(out)
}

/// A name in Final Fantasy III's letters (USA): A-Z from 0x80, a-z from 0x9A, digits from 0xB4, 0xFF the end. None for
/// any other byte.
fn ff6_name(bytes: &[u8]) -> Option<String> {
    let mut out = String::new();
    for &b in bytes {
        let c = match b {
            0xFF => break,
            0x80..=0x99 => (b'A' + (b - 0x80)) as char,
            0x9A..=0xB3 => (b'a' + (b - 0x9A)) as char,
            0xB4..=0xBD => (b'0' + (b - 0xB4)) as char,
            0xFE => ' ',
            _ => return None,
        };
        out.push(c);
    }
    let out = out.trim().to_string();
    (!out.is_empty()).then(|| shown_name(&out))
}

/// Link's Awakening DX (zladx/LADX-Disassembly `constants/memory/sram.asm`, `wram.asm`): from 0x100 on three files of
/// 0x3AD bytes, each starting with 1, 3, 5, 7, 9 (it has no sum), then its $D800-$DB7F: the name at $DB4F-$DB53, heart
/// containers at $DB5B, the eight instruments at $DB65-$DB6C (bit 1 each). The game writes the 1, 3, 5, 7, 9 into all
/// three places when it first starts; a file is there when its name is (the player select's count, `func_5DC0`).
fn links_awakening_with_card(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>, Memory) {
    const SIZE: usize = 0x3AD;
    if s.len() < 0x100 + 3 * SIZE {
        return (None, None, Memory::default());
    }
    let file = |i: usize| -> Option<&[u8]> {
        let f = &s[0x100 + i * SIZE..0x100 + (i + 1) * SIZE];
        let name = &f[5 + 0xDB4F - 0xD800..5 + 0xDB54 - 0xD800];
        (f[..5] == [1, 3, 5, 7, 9] && name.iter().any(|&b| b != 0)).then_some(f)
    };
    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| file(i).map(|f| (i, print(f)))).collect();
    let memory = pick(&valid, 3, before);
    let Some(idx) = memory.current else { return (None, None, memory) };
    let Some(f) = file(idx) else { return (None, None, memory) };
    let at = |ram: usize| f[5 + ram - 0xD800];
    let hearts = at(0xDB5B);
    let instruments: Vec<u8> = (0xDB65..=0xDB6C).map(at).collect();
    // Nothing here has a sum, so only what the game can hold: 3 to 14 hearts, instrument bytes of the flags it sets.
    if !(3..=14).contains(&hearts) || instruments.iter().any(|b| b & !0x07 != 0) {
        return (None, None, memory);
    }
    let done = instruments.iter().filter(|b| *b & 0x02 != 0).count() as u8;
    let progress = Progress::Instruments { done, hearts };
    let slot_label = (valid.len() > 1).then(|| format!("File {}", idx + 1));
    let card = crate::case_knows_card::links_awakening_card(&progress, slot_label, f);
    (Some(progress), Some(card), memory)
}

/// Majora's Mask (USA; zeldaret/mm `z_sram_NES.c`, `include/z64save.h`): the flash (128 KiB; in mupen64plus's `.srm`
/// from 0x28800), pages of 128 bytes. Each of the two files has its new-cycle save at page 0 or 0x80 (backup 0x40
/// further on) and its owl save at page 0x100 or 0x200 (backup at 0x180, 0x280); the owl save, when there is one, is
/// where the player stopped. A save is good when it says "ZELDA3" at 0x24 and its bytes, its sum's own word as 0, add up
/// to that word at 0x100A (over 0x100C bytes, an owl save over 0x3CA0), big-endian; the most health at 0x34 (16 a heart),
/// the quest items at 0xBC (the remains bits 0-3, `QUEST_REMAINS_*`). Some emulators keep the 32-bit words the other way
/// round: whichever order shows "ZELDA3" is read.
fn majoras_mask_with_card(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>, Memory) {
    let flash: Vec<u8> = match s.len() {
        n if n >= 0x48800 => s[0x28800..0x48800].to_vec(),
        n if n >= 0x20000 => s[..0x20000].to_vec(),
        _ => return (None, None, Memory::default()),
    };
    let flipped: Vec<u8> = flash.chunks(4).flat_map(|w| w.iter().rev().copied()).collect();
    let starts = [0usize, 0x2000, 0x4000, 0x6000, 0x8000, 0xC000, 0x10000, 0x14000];
    let marked = |f: &[u8]| starts.iter().any(|&at| f[at + 0x24..at + 0x2A] == *b"ZELDA3");
    let flash = if !marked(&flash) && marked(&flipped) { flipped } else { flash };
    let good = |at: usize, size: usize| -> Option<&[u8]> {
        let f = &flash[at..at + size];
        let sum = f.iter().enumerate().filter(|(i, _)| !(0x100A..0x100C).contains(i)).fold(0u16, |a, (_, b)| a.wrapping_add(*b as u16));
        (f[0x24..0x2A] == *b"ZELDA3" && sum == u16::from_be_bytes([f[0x100A], f[0x100B]])).then_some(f)
    };
    // File i: its owl save (main, then backup), else its new-cycle save.
    let file = |i: usize| -> Option<&[u8]> {
        let owl = [0x8000 + 0x8000 * i, 0xC000 + 0x8000 * i].into_iter().find_map(|at| good(at, 0x3CA0));
        owl.or_else(|| [0x4000 * i, 0x4000 * i + 0x2000].into_iter().find_map(|at| good(at, 0x100C)))
    };
    let valid: Vec<(usize, u32)> = (0..2).filter_map(|i| file(i).map(|f| (i, print(&f[..0x100C])))).collect();
    let memory = pick(&valid, 2, before);
    let Some(idx) = memory.current else { return (None, None, memory) };
    let Some(f) = file(idx) else { return (None, None, memory) };
    let max = i16::from_be_bytes([f[0x34], f[0x35]]);
    if max % 16 != 0 || !(48..=320).contains(&max) {
        return (None, None, memory);
    }
    let remains = (f[0xBF] & 0x0F).count_ones() as u8;
    let progress = Progress::Remains { done: remains, hearts: (max / 16) as u8 };
    let slot_label = (valid.len() > 1).then(|| format!("File {}", idx + 1));
    let card = crate::case_knows_card::majoras_mask_card(&progress, slot_label, f);
    (Some(progress), Some(card), memory)
}

/// Oracle of Ages and Seasons (Stewmath/oracles-disasm `code/fileManagement.s`): three files of 0x550 bytes at 0x10,
/// 0x560, 0xAB0 with copies at 0x1000, 0x1550, 0x1AA0; each starts with the 16-bit sum of its words after the first and
/// the game's string ("Z21216-0" Ages, "Z11216-0" Seasons). The file is the game's $C5B0 on (`include/wram.s`): the most
/// health (4 a heart) at $C6AB in Ages, $C6A3 in Seasons; the essences, a bit each, at $C6BF and $C6BB.
fn oracle(s: &[u8], ages: bool, before: Option<&Memory>) -> (Option<Progress>, Memory) {
    const SIZE: usize = 0x550;
    if s.len() < 0x2000 {
        return (None, Memory::default());
    }
    let string: &[u8] = if ages { b"Z21216-0" } else { b"Z11216-0" };
    let file = |i: usize| -> Option<&[u8]> {
        [[0x10, 0x560, 0xAB0][i], [0x1000, 0x1550, 0x1AA0][i]].into_iter().map(|at| &s[at..at + SIZE]).find(|f| {
            let sum = (1..SIZE / 2).fold(0u16, |a, w| a.wrapping_add(u16le(f, 2 * w)));
            sum == u16le(f, 0) && &f[2..10] == string
        })
    };
    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| file(i).map(|f| (i, print(f)))).collect();
    let memory = pick(&valid, 3, before);
    let Some(f) = memory.current.and_then(file) else { return (None, memory) };
    let (max, essences) = if ages { (f[0xC6AB - 0xC5B0], f[0xC6BF - 0xC5B0]) } else { (f[0xC6A3 - 0xC5B0], f[0xC6BB - 0xC5B0]) };
    if max % 4 != 0 || !(12..=80).contains(&max) {
        return (None, memory);
    }
    (Some(Progress::Essences { done: essences.count_ones() as u8, hearts: max / 4 }), memory)
}

/// The Minish Cap's EEPROM (8 KiB; zeldaret/tmc `save.c`): three files of 0x500 bytes at 0x80, 0x580, 0xA80, each with
/// a copy 0x1000 further on and an 8-byte status (0x30, 0x40, 0x50; copies at 0x1030…): the sum, its negative and
/// "MCZ3", the sum being `CalculateChecksum` of the status word and the file. The header (status 0x20, 16 bytes at 0x70)
/// says which file was chosen last. Emulators keep the EEPROM in 8-byte blocks as the chip has them, which some store
/// byte for byte reversed: whichever order shows the game's "MCZ3" is read.
fn minish_cap(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Memory) {
    if s.len() < 0x2000 {
        return (None, Memory::default());
    }
    let straight = &s[..0x2000];
    let reversed: Vec<u8> = straight.chunks(8).flat_map(|b| b.iter().rev().copied()).collect();
    let mcz3 = |e: &[u8]| (0..4).any(|i| (0..2).any(|c| &e[0x20 + 0x10 * i + 0x1000 * c + 4..0x20 + 0x10 * i + 0x1000 * c + 8] == b"3ZCM"));
    let e: &[u8] = if mcz3(straight) { straight } else if mcz3(&reversed) { &reversed } else { return (None, Memory::default()) };
    // `CalculateChecksum`: each 16-bit word XOR the bytes still to go, added up.
    let sum = |b: &[u8]| (0..b.len() / 2).fold(0u32, |a, w| a.wrapping_add((u16le(b, 2 * w) ^ (b.len() - 2 * w) as u16) as u32)) as u16;
    // A place's data when one of its two copies has a valid status (`ReadSaveFileStatus` tries the 8 bytes after too)
    // and the sum.
    let read = |status: usize, data: usize, size: usize| -> Option<&[u8]> {
        [0, 0x1000].into_iter().find_map(|c| {
            let d = &e[data + c..data + c + size];
            [status + c, status + c + 8].into_iter().find_map(|at| {
                let (one, two) = (u16le(e, at), u16le(e, at + 2));
                let want = sum(&e[at + 4..at + 8]).wrapping_add(sum(d));
                (&e[at + 4..at + 8] == b"3ZCM" && one == want && two == want.wrapping_neg()).then_some(d)
            })
        })
    };
    let file = |i: usize| read(0x30 + 0x10 * i, 0x80 + 0x500 * i, 0x500).filter(|f| f[0] == 0 && f[1] == 1);
    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| file(i).map(|f| (i, print(f)))).collect();
    let mut memory = pick(&valid, 3, before);
    // The header: "the signature", then the file chosen last.
    if let Some(h) = read(0x20, 0x70, 0x10) {
        if (h[4] as usize) < 3 && memory.prints[h[4] as usize] != 0 {
            memory.current = Some(h[4] as usize);
        }
    }
    let Some(f) = memory.current.and_then(file) else { return (None, memory) };
    // `Stats` at 0xA8: the most health at 3 (8 a heart, 3 to 20 hearts); the inventory at 0xF2, 2 bits an item
    // (`GetInventoryValue`), the elements items 0x40 to 0x43.
    let max = f[0xA8 + 3];
    if max % 8 != 0 || !(24..=160).contains(&max) {
        return (None, memory);
    }
    let elements = f[0xF2 + 0x10];
    let done = (0..4).filter(|k| (elements >> (2 * k)) & 3 != 0).count() as u8;
    (Some(Progress::Elements { done, hearts: max / 8 }), memory)
}

/// A Link to the Past: three files of 0x500 bytes, each with a mirror 0xF00 further on, marked 0x55AA at 0x3E5, whose
/// words add up to 0x5A5A; the file is the game's $7E:F000 on.
fn link_to_the_past_with_card(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>, Memory) {
    const SIZE: usize = 0x500;
    if s.len() < 0x2000 {
        return (None, None, Memory::default());
    }
    let file = |i: usize| -> Option<&[u8]> {
        [i * SIZE, i * SIZE + 0xF00].into_iter().map(|at| &s[at..at + SIZE]).find(|f| {
            let sum = (0..SIZE / 2).fold(0u16, |a, w| a.wrapping_add(u16le(f, w * 2)));
            sum == 0x5A5A && u16le(f, 0x3E5) == 0x55AA
        })
    };
    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| file(i).map(|f| (i, print(f)))).collect();
    let memory = pick(&valid, 3, before);
    let Some(idx) = memory.current else { return (None, None, memory) };
    let Some(f) = file(idx) else { return (None, None, memory) };
    let (health, progress) = (f[0x36C], f[0x3C5]);
    if health % 8 != 0 || !(24..=160).contains(&health) || progress > 3 {
        return (None, None, memory);
    }
    let quest = Progress::Quest { pendants: (f[0x374] & 0x07).count_ones() as u8, crystals: (f[0x37A] & 0x7F).count_ones() as u8, hearts: health / 8, dark_world: progress >= 3 };
    let slot_label = (valid.len() > 1).then(|| format!("File {}", idx + 1));
    let card = crate::case_knows_card::link_to_the_past_card(&quest, slot_label, f);
    (Some(quest), Some(card), memory)
}

/// Fire Emblem (USA, the seventh; FireEmblemUniverse-style decomp 7ucina/fireemblem7u) and The Sacred Stones (USA, the
/// eighth; FireEmblemUniverse/fireemblem8u), the same 32 KiB layout (`sram-layout.h`, `bmsave-lib.c`, `bmsave.c`): at 0
/// the global header (magics at 8 and 0xC, `Checksum16` of its first 0x50 bytes at 0x60, the file saved last at 0x62),
/// at 0x64 one block entry of 0x10 bytes per save (magics, the block's place and size, `Checksum32` of its bytes), the
/// three games first. A game block starts with the play state (`struct PlaySt`): the clock in frames at 0, the chapter
/// at 0xE, the state bits at 0x14 (0x04 after the end, 0x20 finished, 0x40 the hard mode), the story at 0x1B, in The
/// Sacred Stones the options at 0x40 (bit 21: Normal rather than Easy) and the save menu's kind at 0x4A.
fn fire_emblem(s: &[u8], eighth: bool, before: Option<&Memory>) -> (Option<Progress>, Memory) {
    const MAGIC16: u16 = 0x200A;
    let (head_magic, game_magic) = if eighth { (0x40624, 0x40624) } else { (0x30317, 0x11217) };
    if s.len() < 0x8000 {
        return (None, Memory::default());
    }
    let sum16 = |b: &[u8]| {
        let (add, xor) = (0..b.len() / 2).fold((0u32, 0u32), |(a, x), w| (a + u16le(b, 2 * w) as u32, x ^ u16le(b, 2 * w) as u32));
        add.wrapping_add(xor) as u16
    };
    if u32le(s, 8) != head_magic || u16le(s, 0xC) != MAGIC16 || sum16(&s[..0x50]) != u16le(s, 0x60) {
        return (None, Memory::default());
    }
    let block = |i: usize| -> Option<&[u8]> {
        let e = &s[0x64 + i * 0x10..0x64 + (i + 1) * 0x10];
        let (at, size) = (u16le(e, 8) as usize, u16le(e, 10) as usize);
        if u32le(e, 0) != game_magic || u16le(e, 4) != MAGIC16 || size < 0x4C || at + size > s.len() {
            return None;
        }
        let b = &s[at..at + size];
        let (add, xor) = (0..size / 2).fold((0u32, 0u32), |(a, x), w| (a + u16le(b, 2 * w) as u32, x ^ u16le(b, 2 * w) as u32));
        ((add & 0xFFFF) | (xor << 16) == u32le(e, 12)).then_some(b)
    };
    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| block(i).map(|b| (i, print(b)))).collect();
    let mut memory = pick(&valid, 3, before);
    let last = s[0x62] as usize;
    if last < 3 && memory.prints[last] != 0 {
        memory.current = Some(last);
    }
    let Some(b) = memory.current.and_then(block) else { return (None, memory) };
    let frames = u32le(b, 0);
    let (hours, minutes) = (frames / 216_000, (frames / 3600 % 60) as u8);
    let (index, bits, story) = (b[0xE], b[0x14], b[0x1B]);
    if hours > 9999 || !(1..=3).contains(&story) {
        return (None, memory);
    }
    let chapter = if bits & 0x20 != 0 {
        Some("Epilogue".to_string())
    } else if eighth && (bits & 0x04 != 0 || (b[0x4A] >> 1) & 7 == 4) {
        // After the end (the creature campaign) or saved on a skirmish or tower: the menu names a place of the world map.
        None
    } else if eighth {
        fe8_chapter(index)
    } else {
        fe7_chapter(index, story)
    };
    let lord = match (eighth, story) {
        (false, 1) => Some("Lyn"),
        (false, 2) => Some("Eliwood"),
        (false, 3) => Some("Hector"),
        (true, 2) => Some("Eirika"),
        (true, 3) => Some("Ephraim"),
        _ => None,
    };
    // The mode (the hard bit, The Sacred Stones' Normal bit) is on no screen of the games' save menus, so no save the
    // game wrote could confirm it (15.11.): not shown (`Release::verified`'s rule: a wrong line is worse than none).
    (Some(Progress::Chapter { chapter, lord, mode: None, hours: hours as u16, minutes }), memory)
}

/// A chapter's name as a part of the line: "Prologue", "Chapter 9", "Chapter 7x", "Final chapter".
fn chapter_name(n: &str) -> String {
    match n {
        "0" => "Prologue".into(),
        "F" => "Final chapter".into(),
        n if n.ends_with('x') => format!("Chapter {}x", &n[..n.len() - 1]),
        n => format!("Chapter {n}"),
    }
}

/// The seventh's chapters by number (7ucina/fireemblem7u `constants/chapters.h`) as each story counts them: Lyn's
/// tale, then Eliwood's and Hector's ("" where that story doesn't have it).
fn fe7_chapter(index: u8, story: u8) -> Option<String> {
    const LYN: [&str; 12] = ["0", "1", "2", "3", "4", "5", "6", "7", "7x", "8", "9", "10"];
    const LORDS: [(&str, &str); 36] = [
        ("11", ""), ("", "11"), ("12", "12"), ("13", "13"), ("13x", "13x"), ("14", "14"), ("", "15"), ("15", "16"),
        ("16", "17"), ("16x", "17x"), ("17", "18"), ("18", "19"), ("18x", "19x"), ("", "19x"), ("19", "20"),
        ("20", "21"), ("21", "22"), ("22", "23"), ("22x", "23x"), ("23", "24"), ("23", "24"), ("", "25"), ("24", "26"),
        ("25", "27"), ("25", "27"), ("26", "28"), ("26x", "28x"), ("27", "29"), ("28", ""), ("", "30"), ("29", "31"),
        ("29x", "31x"), ("30", "32"), ("", "32x"), ("F", "F"), ("F", "F"),
    ];
    let n = match story {
        1 => *LYN.get(index as usize)?,
        2 => LORDS.get((index as usize).checked_sub(0x0C)?)?.0,
        _ => LORDS.get((index as usize).checked_sub(0x0C)?)?.1,
    };
    (!n.is_empty()).then(|| chapter_name(n))
}

/// The Sacred Stones' chapters by number (fireemblem8u `constants/chapters.h`): the common part, then Eirika's and
/// Ephraim's routes (each with its chapter 11 apart). The towers, ruins and skirmishes have none.
fn fe8_chapter(index: u8) -> Option<String> {
    const COMMON: [&str; 10] = ["0", "1", "2", "3", "4", "5x", "5", "6", "7", "8"];
    const ROUTE: [&str; 13] = ["9", "10", "12", "13", "14", "15", "16", "17", "18", "19", "20", "21", "21x"];
    let n = match index {
        0x00..=0x09 => COMMON[index as usize],
        0x0A..=0x16 => ROUTE[index as usize - 0x0A],
        0x17..=0x23 => ROUTE[index as usize - 0x17],
        0x3D | 0x3E => "11",
        _ => return None,
    };
    Some(chapter_name(n))
}

/// Donkey Kong Country 1, 2 and 3 (USA), three files in 2 KiB, none saying it was played last (the one whose bytes
/// changed is). The first: six slots of 0x154 bytes from 8, a file the first of each pair (the second is the contest's
/// other player), "ARER" at 4, the XOR of the words from 4 to 0x114 at 0, their sum at 2; the share at 0x0E. The
/// second and third: files of 0x2A8 bytes from 8 (0x28A bytes from 0x62 in the third), the sum and XOR of the words
/// from 6 up to 0x2A0 (0x288) at 0 and 2, 0x52/0x53 and the file's kind (0-2) at 4; the first player's part from 6:
/// its clock in frames at +0 (the third +0x0A), its share at +4 (+0x0E). The third stores a sum of 0 as 1.
fn donkey_kong(s: &[u8], kind: Kind, before: Option<&Memory>) -> (Option<Progress>, Memory) {
    if s.len() < 0x800 {
        return (None, Memory::default());
    }
    let words = |f: &[u8], from: usize, to: usize| (from..=to).step_by(2).fold((0u16, 0u16), |(a, x), w| (a.wrapping_add(u16le(f, w)), x ^ u16le(f, w)));
    let kong = |f: &[u8]| f[4] & 0xFE == 0x52 && f[5] <= 2;
    let file = |i: usize| -> Option<&[u8]> {
        match kind {
            DonkeyKong1 => {
                let slot = |k: usize| &s[8 + k * 0x154..8 + (k + 1) * 0x154];
                let good = |f: &[u8]| {
                    let (sum, xor) = words(f, 4, 0x114);
                    &f[4..8] == b"ARER" && xor == u16le(f, 0) && sum == u16le(f, 2)
                };
                let f = slot(2 * i);
                // A contest file is only there with its second player's slot.
                (good(f) && (f[8] != 2 || good(slot(2 * i + 1)))).then_some(f)
            }
            DonkeyKong2 => {
                let f = &s[8 + i * 0x2A8..8 + (i + 1) * 0x2A8];
                let (sum, xor) = words(f, 6, 0x2A0);
                (kong(f) && sum == u16le(f, 0) && xor == u16le(f, 2)).then_some(f)
            }
            _ => {
                let f = &s[0x62 + i * 0x28A..0x62 + (i + 1) * 0x28A];
                let (sum, xor) = words(f, 6, 0x288);
                (kong(f) && u16le(f, 0) != 0 && sum.max(1) == u16le(f, 0) && xor == u16le(f, 2)).then_some(f)
            }
        }
    };
    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| file(i).map(|f| (i, print(f)))).collect();
    let memory = pick(&valid, 3, before);
    let Some(f) = memory.current.and_then(file) else { return (None, memory) };
    let (percent, of, frames) = match kind {
        DonkeyKong1 => (f[0x0E], 101, None),
        DonkeyKong2 => (f[6 + 4], 102, Some(u32le(f, 6))),
        _ => (f[6 + 0x0E], 105, Some(u32le(f, 6 + 0x0A))),
    };
    if percent > of {
        return (None, memory);
    }
    let clock = frames.map(|f| ((f / 216_000) as u16, (f / 3600 % 60) as u8)).filter(|(h, _)| *h < 1000);
    (Some(Progress::Complete { percent, of, clock }), memory)
}

/// Chrono Trigger (USA): three slots of 0xA00 bytes, each with its sum at 0x1FF0 + 2n (the 16-bit words added from the
/// slot's end to its start, the carry of each addition going into the next, the last one dropped) and 0xE41B at
/// 0x1FF8 + 2n when it holds a game; the slot saved last at 0x1FE0. In a slot: the party (character numbers 0-6) at
/// 0x580, the names (6 bytes each) at 0x5B0, a character's level at 0x200 + 0x50n + 0x12, the clock from 0x5E3 as the game
/// keeps it in RAM ($7E0400): frames, seconds, then one byte per digit, minute units, minute tens, hour units, hour tens (its
/// menu's TIME is tens * 10 + units; checked against the game's own saves and display, not Data Crystal's map).
fn chrono_trigger_with_card(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>, Memory) {
    if s.len() < 0x2000 {
        return (None, None, Memory::default());
    }
    let slot = |i: usize| -> Option<&[u8]> {
        let f = &s[i * 0xA00..(i + 1) * 0xA00];
        let mut sum = 0u32;
        for w in (0..0x500).rev() {
            if sum > 0xFFFF {
                sum -= 0xFFFF;
            }
            sum += u16le(f, 2 * w) as u32;
        }
        (sum as u16 == u16le(s, 0x1FF0 + 2 * i) && u16le(s, 0x1FF8 + 2 * i) == 0xE41B).then_some(f)
    };
    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| slot(i).map(|f| (i, print(f)))).collect();
    let mut memory = pick(&valid, 3, before);
    let last = s[0x1FE0] as usize;
    if last < 3 && memory.prints[last] != 0 {
        memory.current = Some(last);
    }
    let Some(idx) = memory.current else { return (None, None, memory) };
    let Some(f) = slot(idx) else { return (None, None, memory) };
    let [seconds, min_units, min_tens, hour_units, hour_tens] = [f[0x5E4], f[0x5E5], f[0x5E6], f[0x5E7], f[0x5E8]];
    if seconds > 59 || min_units > 9 || min_tens > 5 || hour_units > 9 || hour_tens > 9 {
        return (None, None, memory);
    }
    let (hours, minutes) = (hour_tens as u16 * 10 + hour_units as u16, min_tens * 10 + min_units);
    let mut members = Vec::new();
    for &id in &f[0x580..0x583] {
        let id = id as usize;
        if id >= 7 {
            continue;
        }
        let ch = &f[0x200 + 0x50 * id..0x200 + 0x50 * (id + 1)];
        let level = ch[0x12];
        let Some(name) = chrono_name(&f[0x5B0 + 6 * id..0x5B0 + 6 * id + 6]) else { continue };
        if !(1..=99).contains(&level) {
            continue;
        }
        let cur_hp = u16le(ch, 0x03);
        let max_hp = u16le(ch, 0x05);
        let hp = ((1..=999).contains(&max_hp) && cur_hp <= max_hp).then_some((cur_hp, max_hp));
        members.push(crate::case_knows_card::PartyMember { name, level, hp, is_egg: false, icon_index: None });
    }
    let leader = f[0x580] as usize;
    let lead = if leader < 7 {
        let level = f[0x200 + 0x50 * leader + 0x12];
        chrono_name(&f[0x5B0 + 6 * leader..0x5B0 + 6 * leader + 6]).filter(|_| (1..=99).contains(&level)).map(|n| (n, level))
    } else {
        None
    };
    let progress = Progress::Hero { lead, hours, minutes };
    let mut stats = Vec::new();
    let gold = f[0x5E0] as u32 | ((f[0x5E1] as u32) << 8) | ((f[0x5E2] as u32) << 16);
    if gold <= 9_999_999 && gold > 0 {
        stats.push(("Gold", crate::case_knows_card::format_thousands(gold)));
    }
    let slot_label = (valid.len() > 1).then(|| format!("File {}", idx + 1));
    let card = crate::case_knows_card::rpg_party_card(&progress, slot_label, Some((hours, minutes)), members, stats);
    (Some(progress), Some(card), memory)
}

/// A name in Chrono Trigger's letters (USA): A-Z from 0xA0, a-z from 0xBA, digits from 0xD4, 0xFF a space, 0 the end.
fn chrono_name(bytes: &[u8]) -> Option<String> {
    let mut out = String::new();
    for &b in bytes {
        let c = match b {
            0 => break,
            0xA0..=0xB9 => (b'A' + (b - 0xA0)) as char,
            0xBA..=0xD3 => (b'a' + (b - 0xBA)) as char,
            0xD4..=0xDD => (b'0' + (b - 0xD4)) as char,
            0xFF => ' ',
            _ => return None,
        };
        out.push(c);
    }
    let out = out.trim().to_string();
    (!out.is_empty()).then(|| shown_name(&out))
}

/// Golden Sun (`lost_age`: The Lost Age), 64 KiB of flash in records that start "CAMELOT", their number (the three
/// files are 0-2) at 7, the sum of their bytes from 0x10 (16 bits) at 8 and a count that grows with each save at 0xA;
/// of two records with one number the higher count is the newer. The first game's records are 0x1000 bytes (the sum
/// leaving out the last 8), The Lost Age's 0x3000. From 0x10 the file: the leader's name (12 bytes, 0 the end) and
/// level (0: no file) and the clock in frames at 0x10, as the file screen shows them (the games' file screens put a
/// clock written at 0x10 of a test's save on screen and leave the one at 0x244 aside, 15.11.).
fn golden_sun(s: &[u8], lost_age: bool, before: Option<&Memory>) -> (Option<Progress>, Memory) {
    let (size, summed) = if lost_age { (0x3000, 0x3000) } else { (0x1000, 0xFF8) };
    if s.len() < 0x10000 {
        return (None, Memory::default());
    }
    let mut newest: [Option<(u16, usize)>; 3] = [None; 3];
    for at in (0..0x10000 - size + 1).step_by(size) {
        let r = &s[at..at + size];
        let number = r[7] as usize;
        if &r[..7] != b"CAMELOT" || number > 2 {
            continue;
        }
        let sum = r[0x10..summed].iter().fold(0u32, |a, b| a + *b as u32) as u16;
        if sum != u16le(r, 8) {
            continue;
        }
        let count = u16le(r, 0xA);
        if newest[number].is_none_or(|(c, _)| count > c) {
            newest[number] = Some((count, at));
        }
    }
    let file = |i: usize| -> Option<&[u8]> { newest[i].map(|(_, at)| &s[at + 0x10..at + size]).filter(|f| f[0x0C] != 0) };
    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| file(i).map(|f| (i, print(f)))).collect();
    let memory = pick(&valid, 3, before);
    let Some(f) = memory.current.and_then(file) else { return (None, memory) };
    let level = f[0x0C];
    let frames = u32le(f, 0x10);
    let (hours, minutes) = (frames / 216_000, (frames / 3600 % 60) as u8);
    if level > 99 || hours > 999 {
        return (None, memory);
    }
    let lead = golden_sun_name(&f[..12]).map(|n| (n, level));
    (Some(Progress::Hero { lead, hours: hours as u16, minutes }), memory)
}

/// A name in Golden Sun's letters: plain Latin-1 (the Western releases), 0 the end; None for anything but letters.
pub(crate) fn golden_sun_name(bytes: &[u8]) -> Option<String> {
    let mut out = String::new();
    for &b in bytes {
        match b {
            0 => break,
            b'A'..=b'Z' | b'a'..=b'z' | b' ' | b'-' | b'.' | b'\'' | 0xC0..=0xD6 | 0xD8..=0xF6 | 0xF8..=0xFF => out.push(b as char),
            _ => return None,
        }
    }
    let out = out.trim().to_string();
    (!out.is_empty()).then_some(out)
}

/// Kirby & the Amazing Mirror (USA; katam `save.c`): a block is an 8-byte check (the sum of its 16-bit words, its
/// complement, its negative, 0) and then its bytes; each comes twice, the first copy believed when it is good. First the
/// game's own block (4 bytes, twice), from 24 the three files' world, 0x30C bytes each (twice: copies 2n and 2n+1):
/// 0x20 + 0x80 bytes of the world's state, the doors visited (0x23E), the treasures (0x24: the chests' 16 bytes, then
/// the shards' bits as a 32-bit word), the two encounters (4 each) and the helpers' state (2), the sizes of the ROM's own
/// table (`gWorldProps`; checked in a save the game wrote, 15.11.). A world never played is all zeros. The
/// file select's percentage is worked out from tables in the ROM at each start and never saved: the shards are what
/// the save itself says.
fn kirby_mirror(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Memory) {
    const WORLD: usize = 0x30C;
    const AT: usize = 2 * (8 + 4);
    if s.len() < AT + 6 * (8 + WORLD) {
        return (None, Memory::default());
    }
    let copy = |k: usize| -> Option<&[u8]> {
        let b = &s[AT + k * (8 + WORLD)..AT + (k + 1) * (8 + WORLD)];
        let a = (0..WORLD / 2).fold(0u16, |a, w| a.wrapping_add(u16le(b, 8 + 2 * w)));
        let check = [a, !a, (!a).wrapping_add(1), 0];
        (0..4).all(|i| u16le(b, 2 * i) == check[i]).then_some(&b[8..])
    };
    let world = |i: usize| -> Option<&[u8]> { copy(2 * i).or_else(|| copy(2 * i + 1)).filter(|w| w.iter().any(|b| *b != 0)) };
    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| world(i).map(|w| (i, print(w)))).collect();
    let memory = pick(&valid, 3, before);
    let Some(w) = memory.current.and_then(world) else { return (None, memory) };
    let shards = u32le(w, 0x20 + 0x80 + 0x23E + 0x10);
    if shards & !0xFF != 0 {
        return (None, memory);
    }
    (Some(Progress::Shards { done: shards.count_ones() as u8 }), memory)
}

/// Super Mario RPG (USA; Yoshifanatic1's disassembly, checked against the ROM): four slots of 0x800 bytes in the first
/// 8 KiB (snes9x writes 32 KiB), each a copy of $7FF800-$7FFFFB: its bytes added up (16 bits), the complement of that
/// sum at 0x7FC; 0xFF in the first byte of a free slot; the slot chosen last in slot 0 at 0x7FE. Mario's level is a
/// slot's first byte, as the file select shows it; the game keeps no clock. Checked against a save the game wrote.
fn mario_rpg(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Memory) {
    if s.len() < 0x2000 {
        return (None, Memory::default());
    }
    let slot = |i: usize| -> Option<&[u8]> {
        let f = &s[i * 0x800..(i + 1) * 0x800];
        let sum = f[..0x7FC].iter().fold(0u16, |a, b| a.wrapping_add(*b as u16));
        (f[0] != 0xFF && !sum == u16le(f, 0x7FC)).then_some(f)
    };
    let valid: Vec<(usize, u32)> = (0..4).filter_map(|i| slot(i).map(|f| (i, print(f)))).collect();
    let mut memory = pick(&valid, 4, before);
    let last = s[0x7FE] as usize;
    if last < 4 && memory.prints[last] != 0 {
        memory.current = Some(last);
    }
    let Some(f) = memory.current.and_then(slot) else { return (None, memory) };
    let level = f[0];
    if !(1..=30).contains(&level) {
        return (None, memory);
    }
    (Some(Progress::Party { lead: ("Mario".to_string(), level), friends: 0 }), memory)
}

/// Lufia II's random numbers (the game's `$80:82E7`/`$80:832D`/`$80:914B`): a subtractive generator of 55 bytes seeded
/// with one byte, each number scaled to 0-254.
struct Lufia2Random {
    t: [u8; 55],
    i: usize,
}

impl Lufia2Random {
    fn new(seed: u8) -> Self {
        let mut t = [0u8; 55];
        t[54] = seed;
        let (mut mj, mut mk, mut x) = (seed, 1u8, 0usize);
        for _ in 0..55 {
            x = (x + 21) % 55;
            let d = mj.wrapping_sub(mk);
            mj = mk;
            t[x] = mk;
            mk = d;
        }
        let mut r = Lufia2Random { t, i: 54 };
        for _ in 0..3 {
            r.refill();
        }
        r
    }
    fn refill(&mut self) {
        for x in 0..24 {
            self.t[x] ^= self.t[x + 31];
        }
        for x in 24..55 {
            self.t[x] ^= self.t[x - 24];
        }
    }
    fn next(&mut self) -> u8 {
        self.i += 1;
        if self.i >= 55 {
            self.refill();
            self.i = 0;
        }
        ((0xFF * self.t[self.i] as u32) >> 8) as u8
    }
}

/// Lufia II (USA; the game's save and load routines read from the ROM, Cellenseres/Lufia2Decomp): four slots of 0x800
/// bytes; a slot whose first byte has its high four bits set is free, the low two bits of slot 0's first byte name the
/// slot saved last. From 4 on a slot is scrambled with the game's random numbers, seeded by its second byte; its
/// 16-bit words from 4 added to 0x6502 make the word at 2. Unscrambled: the hero's name (5 bytes, back to front) at
/// 0x3C8, the party's leader at 0x3D1 (0 the hero), the clock at 0x3F6 (seconds, minutes, hours), the characters'
/// levels at 0x5F1 + 0x3D n (doubled). Checked against saves the game wrote.
fn lufia_2(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Memory) {
    if s.len() < 0x2000 {
        return (None, Memory::default());
    }
    let slot = |i: usize| -> Option<Vec<u8>> {
        let f = &s[i * 0x800..(i + 1) * 0x800];
        let sum = (2..0x400).fold(0x6502u16, |a, w| a.wrapping_add(u16le(f, 2 * w)));
        if f[0] & 0xF0 != 0 || sum != u16le(f, 2) {
            return None;
        }
        let mut random = Lufia2Random::new(f[1]);
        let mut b = f.to_vec();
        for x in b.iter_mut().skip(4) {
            *x = x.wrapping_sub(random.next());
        }
        Some(b)
    };
    let valid: Vec<(usize, u32)> = (0..4).filter_map(|i| slot(i).map(|f| (i, print(&f)))).collect();
    let mut memory = pick(&valid, 4, before);
    let last = (s[0] & 3) as usize;
    if memory.prints[last] != 0 {
        memory.current = Some(last);
    }
    let Some(b) = memory.current.and_then(slot) else { return (None, memory) };
    let (hours, minutes) = (b[0x3F8] as u16, b[0x3F7]);
    if minutes > 59 || b[0x3F6] > 59 {
        return (None, memory);
    }
    // Only the hero's name is saved; another leader keeps the line to the clock.
    let level = b[0x5F1] >> 1;
    let name: Vec<u8> = b[0x3C8..0x3CD].iter().rev().copied().collect();
    let lead = (b[0x3D1] == 0 && (1..=99).contains(&level)).then(|| golden_sun_name(&name)).flatten().map(|n| (n, level));
    (Some(Progress::Hero { lead, hours, minutes }), memory)
}

/// A recruited Pokémon in a Mystery Dungeon save's bit stream: the level (7 bits, 1 to 100) at bit `level_at`, the name
/// (10 bytes) at bit `name_at`; None when either can't be one.
pub(crate) fn named_pokemon(stream: &[u8], level_at: usize, name_at: usize) -> Option<(String, u8)> {
    let level = bits_lsb(stream, level_at, 7)? as u8;
    let name = (0..10).map(|k| bits_lsb(stream, name_at + 8 * k, 8).map(|b| b as u8)).collect::<Option<Vec<u8>>>()?;
    (1..=100).contains(&level).then(|| golden_sun_name(&name)).flatten().map(|n| (n, level))
}

/// Pokémon Mystery Dungeon: Red Rescue Team (USA; pret/pmd-red `save.c`): 128 KiB of flash, the game's save twice (at 0
/// and 0x6000, 0x57D4 bytes): the sum of its 32-bit words from 4 at 0, the magic 0x05071412 at 0x414; the second copy
/// only when the first one's sum fails, as the game does. From 0x448 the recruited Pokémon as a stream of bits (each
/// value's lowest bit first): 413 records of 323 bits (level 7 bits first, the name 10 bytes from bit 243), and at bit
/// 134791 the leader's record number (16 bits). The clock in the adventure's bits at 0x4EE0: seconds from bit 20,
/// minutes from 26, hours the 14 bits of the word at 0x4EE4, as the game's Continue screen shows it. Checked against a
/// save the game wrote.
fn mystery_dungeon_red(s: &[u8]) -> Option<Progress> {
    const SIZE: usize = 0x57D4;
    let copy = |at: usize| -> Option<&[u8]> {
        let c = s.get(at..at + SIZE)?;
        (sum_u32le(&c[4..])? == u32le(c, 0)).then_some(c)
    };
    let c = copy(0).or_else(|| copy(0x6000))?;
    if u32le(c, 0x414) != 0x0507_1412 {
        return None;
    }
    let stream = &c[0x448..];
    let w = u32le(c, 0x4EE0);
    let (hours, minutes, seconds) = (u16le(c, 0x4EE4) & 0x3FFF, (w >> 26 & 63) as u8, w >> 20 & 63);
    if hours > 9999 || minutes > 59 || seconds > 59 {
        return None;
    }
    let leader = bits_lsb(stream, 134_791, 16)? as usize;
    let lead = if leader < 413 { named_pokemon(stream, 323 * leader, 323 * leader + 243) } else { None };
    Some(Progress::Hero { lead, hours, minutes })
}

/// Pokémon Mystery Dungeon: Blue Rescue Team (USA, Australia): Red's save with another key. Its leader was never seen
/// on the game's own screen, so a leader, a name or a level the game can't have leaves no line, not the clock alone.
fn mystery_dungeon_blue(s: &[u8]) -> Option<Progress> {
    mystery_dungeon_red(s).filter(|p| matches!(p, Progress::Hero { lead: Some(_), .. }))
}

/// Final Fantasy VI Advance (USA; Janne Hellas' FF6 save importer and checksum updater, FF3h for the slot the SNES game
/// shares): 32 KiB, from 0 three slots of 0xA00 bytes, each with its byte sum (16 bits) at 0x9FE, an unused slot all
/// zeros; "FINAL FANTASY VI     ADVANCE" at 0x1F00 and the slot saved last (1-3) at 0x1FF0. In a slot the 16 characters
/// of 0x25 bytes (the name at +2 in the game's letters, the level at +8), their party bits at 0x250 (bits 0-1 the party,
/// 3-4 the place in it, 0 the leader), the active party at 0x6F5, the clock at 0x263 (hours, minutes, seconds). Checked
/// against saves the game wrote and a made one its Load Game screen shows as written.
fn final_fantasy_6_advance_with_card(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>, Memory) {
    const SIZE: usize = 0xA00;
    if s.len() < 0x2000 || &s[0x1F00..0x1F1C] != b"FINAL FANTASY VI     ADVANCE" {
        return (None, None, Memory::default());
    }
    let file = |i: usize| -> Option<&[u8]> {
        let f = &s[i * SIZE..(i + 1) * SIZE];
        let sum = f[..0x9FE].iter().fold(0u16, |a, b| a.wrapping_add(*b as u16));
        (sum == u16le(f, 0x9FE) && f.iter().any(|b| *b != 0)).then_some(f)
    };
    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| file(i).map(|f| (i, print(f)))).collect();
    let mut memory = pick(&valid, 3, before);
    let chosen = s[0x1FF0] as usize;
    if (1..=3).contains(&chosen) && memory.prints[chosen - 1] != 0 {
        memory.current = Some(chosen - 1);
    }
    let Some(idx) = memory.current else { return (None, None, memory) };
    let Some(f) = file(idx) else { return (None, None, memory) };
    let (hours, minutes) = (f[0x263] as u16, f[0x264]);
    if minutes > 59 || f[0x265] > 59 {
        return (None, None, memory);
    }
    let party = f[0x6F5];
    let mut active: Vec<usize> = (0..16).filter(|&c| (1..=3).contains(&party) && f[0x250 + c] & 3 == party).collect();
    active.sort_by_key(|&c| (f[0x250 + c] >> 3) & 3);
    let mut members = Vec::new();
    for c in active.into_iter().take(4) {
        let ch = &f[c * 0x25..(c + 1) * 0x25];
        let level = ch[8];
        let Some(name) = ff6_advance_name(&ch[2..8]) else { continue };
        if !(1..=99).contains(&level) {
            continue;
        }
        let cur_hp = u16le(ch, 9);
        let max_hp = u16le(ch, 11) & 0x3FFF;
        let hp = ((1..=9999).contains(&max_hp) && cur_hp <= max_hp).then_some((cur_hp, max_hp));
        members.push(crate::case_knows_card::PartyMember { name, level, hp, is_egg: false, icon_index: None });
    }
    let lead = (0..16).find(|&c| (1..=3).contains(&party) && f[0x250 + c] & 3 == party && f[0x250 + c] >> 3 & 3 == 0).and_then(|c| {
        let ch = &f[c * 0x25..(c + 1) * 0x25];
        let level = ch[8];
        let name = ff6_advance_name(&ch[2..8])?;
        (1..=99).contains(&level).then_some((name, level))
    });
    let progress = Progress::Hero { lead, hours, minutes };
    let mut stats = Vec::new();
    let gil = f[0x260] as u32 | ((f[0x261] as u32) << 8) | ((f[0x262] as u32) << 16);
    if gil <= 9_999_999 && gil > 0 {
        stats.push(("Gil", crate::case_knows_card::format_thousands(gil)));
    }
    let slot_label = (valid.len() > 1).then(|| format!("File {}", idx + 1));
    let card = crate::case_knows_card::rpg_party_card(&progress, slot_label, Some((hours, minutes)), members, stats);
    (Some(progress), Some(card), memory)
}

/// A name in Final Fantasy VI Advance's letters: A-Z from 0x20, a-z from 0x3A, digits from 0x54, 0 the end. A character
/// not named yet (the game shows "??????") has no name.
fn ff6_advance_name(bytes: &[u8]) -> Option<String> {
    let mut out = String::new();
    for &b in bytes {
        let c = match b {
            0 => break,
            0x20..=0x39 => (b'A' + (b - 0x20)) as char,
            0x3A..=0x53 => (b'a' + (b - 0x3A)) as char,
            0x54..=0x5D => (b'0' + (b - 0x54)) as char,
            _ => return None,
        };
        out.push(c);
    }
    (!out.is_empty()).then(|| shown_name(&out))
}

/// Tactics Ogre: The Knight of Lodis (USA; jiangzhengwenjz/totkol `sub_08002694`, `sub_08002A24`, `sub_080030E0`): 64 KiB
/// of flash in 16 sectors; a save starts a sector with "TOGQST02", its count at 8, its CRC-32 at 0xC, its file at 0x11
/// (0-2; 3 is a suspended battle) and the sector of its second part (0x420 bytes) at 0x12. The CRC is the standard one
/// over both parts with 0xC-0xF, 0x12 and 0x13 read as zeros. Of a file's saves the highest count is the one the game
/// loads, of the three files the highest count was saved last. The file screen's summary from 0x14: the hero's name
/// (8 letters: 0-25 A-Z, 26-51 a-z, 52-61 digits, 0xFF the end), the level at 0x24, the clock at 0x2A (hours, minutes).
/// Checked against a save the game wrote and a made one its file screen shows as written.
fn tactics_ogre(s: &[u8]) -> Option<Progress> {
    if s.len() < 0x10000 {
        return None;
    }
    let good = |k: usize| -> Option<(u32, &[u8])> {
        let h = &s[k * 0x1000..(k + 1) * 0x1000];
        let second = h[0x12] as usize;
        if &h[..8] != b"TOGQST02" || h[0x11] > 2 || second > 15 || second == k {
            return None;
        }
        let mut crc = crc32fast::Hasher::new();
        crc.update(&h[..0xC]);
        crc.update(&[0; 4]);
        crc.update(&h[0x10..0x12]);
        crc.update(&[0, 0]);
        crc.update(&h[0x14..]);
        crc.update(&s[second * 0x1000..second * 0x1000 + 0x420]);
        (crc.finalize() == u32le(h, 0xC)).then_some((u32le(h, 8), h))
    };
    let (_, h) = (0..16).filter_map(good).max_by_key(|(count, _)| *count)?;
    let (level, hours, minutes) = (h[0x24], h[0x2A] as u16, h[0x2B]);
    if minutes > 59 || hours > 99 {
        return None;
    }
    let mut name = String::new();
    for &b in &h[0x14..0x1C] {
        name.push(match b {
            0xFF => break,
            0..=25 => (b'A' + b) as char,
            26..=51 => (b'a' + b - 26) as char,
            52..=61 => (b'0' + b - 52) as char,
            0x89 => ' ',
            _ => return Some(Progress::Hero { lead: None, hours, minutes }),
        });
    }
    let name = name.trim().to_string();
    let lead = (!name.is_empty() && (1..=50).contains(&level)).then_some((name, level));
    Some(Progress::Hero { lead, hours, minutes })
}

/// Breath of Fire II (USA; the game's routines at `$C0:3847`, read from the ROM): three slots of 0xAA0 bytes (copies of
/// $7E:5000), each starting with the sum of its 16-bit words from 2 and "SAN!BOF2"; a slot without the mark is free. From
/// 0x1E0 the characters, 0x40 bytes each: the name (4 ASCII letters, 0 or 0xFF the end), the character at +6 (0 Ryu, 9 the young Ryu of
/// the prologue), the level at +7. The file select shows the first Ryu's name and level, and so does the line; the
/// game's clock isn't shown, as no save made by the game has checked it yet. Checked against a save the game wrote.
fn breath_of_fire_2(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Memory) {
    const SIZE: usize = 0xAA0;
    if s.len() < 3 * SIZE {
        return (None, Memory::default());
    }
    let slot = |i: usize| -> Option<&[u8]> {
        let f = &s[i * SIZE..(i + 1) * SIZE];
        let sum = (1..SIZE / 2).fold(0u16, |a, w| a.wrapping_add(u16le(f, 2 * w)));
        (&f[2..10] == b"SAN!BOF2" && sum == u16le(f, 0)).then_some(f)
    };
    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| slot(i).map(|f| (i, print(f)))).collect();
    let memory = pick(&valid, 3, before);
    let Some(f) = memory.current.and_then(slot) else { return (None, memory) };
    let hero = (0..9).map(|k| &f[0x1E0 + 0x40 * k..0x1E0 + 0x40 * (k + 1)]).find(|c| c[6] == 0 || c[6] == 9);
    let lead = hero.and_then(|c| {
        let end = c[..4].iter().position(|b| *b == 0 || *b == 0xFF).unwrap_or(4);
        let name = &c[..end];
        let plain = !name.is_empty() && name.iter().all(|b| b.is_ascii_alphanumeric() || *b == b' ');
        (plain && (1..=99).contains(&c[7])).then(|| (String::from_utf8_lossy(name).trim().to_string(), c[7]))
    });
    (lead.map(|lead| Progress::Party { lead, friends: 0 }), memory)
}

/// Mario & Luigi: Superstar Saga (USA; jellees/mlss `common.h`, `sub_81233B4`): 8 KiB of EEPROM, its 8-byte blocks kept
/// back to front by mGBA and others (both orders are read): "MALRPG", the files in use as bits at 6, three files of
/// 0x6F8 bytes from 0x10, each its number at 0, the 8-bit sum of the 0x6F0 bytes from 4 at 1 and "AD" at 2. From 4 on:
/// which brother leads (bit 3: Luigi), Mario's level at 0x4C and Luigi's at 0x88 (where the LOAD screen reads them), the
/// play time in frames at 0x6EC. Checked against saves the game wrote and one with changed levels its LOAD screen
/// shows as written.
fn superstar_saga(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Memory) {
    if s.len() < 0x2000 {
        return (None, Memory::default());
    }
    let turned: Vec<u8> = s[..0x2000].chunks(8).flat_map(|b| b.iter().rev().copied()).collect();
    let e: &[u8] = if &turned[..6] == b"MALRPG" {
        &turned
    } else if &s[..6] == b"MALRPG" {
        &s[..0x2000]
    } else {
        return (None, Memory::default());
    };
    let file = |i: usize| -> Option<&[u8]> {
        let f = &e[0x10 + 0x6F8 * i..0x10 + 0x6F8 * (i + 1)];
        let sum = f[4..0x6F4].iter().fold(0u8, |a, b| a.wrapping_add(*b));
        (e[6] >> i & 1 == 1 && f[0] as usize == i && f[1] == sum && &f[2..4] == b"AD").then_some(&f[4..0x6F4])
    };
    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| file(i).map(|f| (i, print(f)))).collect();
    let memory = pick(&valid, 3, before);
    let Some(d) = memory.current.and_then(file) else { return (None, memory) };
    let frames = u32le(d, 0x6EC);
    let (hours, minutes) = ((frames / 216_000) as u16, (frames / 3600 % 60) as u8);
    let luigi = d[0] & 8 != 0;
    let level = if luigi { d[0x88] } else { d[0x4C] };
    if hours > 99 {
        return (None, memory);
    }
    let lead = (1..=99).contains(&level).then(|| ((if luigi { "Luigi" } else { "Mario" }).to_string(), level));
    (Some(Progress::Hero { lead, hours, minutes }), memory)
}

/// Mother 3 (the Japanese game's save code, kept byte for byte by the English fan translation; Data Crystal, the
/// Kurausukun/mother3 decomp): 64 KiB of flash in banks of 0x1000 bytes, each valid when it starts 2, 0x334D and its
/// 16-bit words add up to 0xFFFF. Bank 0 (or its mirror, bank 1) is the game's own: the file saved last at 4 (0 or 1),
/// per file a summary of 0x64 bytes from 8 + 0x64 n, which the Load screen shows (the play time in sixtieths of a
/// second at +0, the leader's name at +0x36 as 16-bit letters, the translation's ASCII less 0x20 with 0xFFFF the end,
/// the level at +0x46), and after it the file's mark (bit 0 at 0x68 + 0x64 n). The file itself is banks 6n + 4 to
/// 6n + 6 with a copy in the next three; one of them must be whole, or the game calls the file damaged. Checked against
/// saves the game wrote and one with a changed summary its Load screen shows as written.
fn mother_3(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Memory) {
    if s.len() < 0x10000 {
        return (None, Memory::default());
    }
    let bank = |n: usize| -> Option<&[u8]> {
        let b = &s[n * 0x1000..(n + 1) * 0x1000];
        let sum = (0..0x800).fold(0u16, |a, w| a.wrapping_add(u16le(b, 2 * w)));
        (u16le(b, 0) == 2 && u16le(b, 2) == 0x334D && sum == 0xFFFF).then_some(b)
    };
    let Some(system) = bank(0).or_else(|| bank(1)) else { return (None, Memory::default()) };
    let summary = |i: usize| -> Option<&[u8]> {
        let whole = [0, 3].iter().any(|copy| (0..3).all(|k| bank(6 * i + 4 + copy + k).is_some()));
        (system[0x68 + 0x64 * i] & 1 == 1 && whole).then(|| &system[8 + 0x64 * i..0x68 + 0x64 * i])
    };
    let valid: Vec<(usize, u32)> = (0..2).filter_map(|i| summary(i).map(|f| (i, print(f)))).collect();
    let mut memory = pick(&valid, 2, before);
    let last = u32le(system, 4) as usize;
    if last < 2 && memory.prints[last] != 0 {
        memory.current = Some(last);
    }
    let Some(f) = memory.current.and_then(summary) else { return (None, memory) };
    let time = u32le(f, 0);
    let (hours, minutes) = (time / 216_000, (time / 3600 % 60) as u8);
    if hours > 999 {
        return (None, memory);
    }
    let level = f[0x46];
    let mut name = String::new();
    for k in 0..8 {
        match u16le(f, 0x36 + 2 * k) {
            0xFFFF => break,
            l @ (0x00 | 0x10..=0x19 | 0x21..=0x3A | 0x41..=0x5A) => name.push((l as u8 + 0x20) as char),
            _ => {
                name.clear();
                break;
            }
        }
    }
    let name = name.trim().to_string();
    let lead = (!name.is_empty() && (1..=99).contains(&level)).then_some((name, level));
    (Some(Progress::Hero { lead, hours: hours as u16, minutes }), memory)
}

/// Sonic the Hedgehog 3 & Knuckles (Mega Drive lock-on FRAM, `skdisasm` `Create_SRAMChecksum`):
/// 84-byte block (8 slots of 10 bytes + `"BD"` magic `0x4244` + 16-bit shift-XOR checksum `0x8810`)
/// at logical `0x140` (primary) and `0x196` (backup). Supports both odd-byte bus-mapped `.srm` and
/// packed `.sav` images by trying odd-mapped first and falling back to packed only on checksum fail.
pub(crate) fn s3k_checksum(blk: &[u8]) -> Option<u16> {
    if blk.len() < 0x52 {
        return None;
    }
    let mut d7 = 0u16;
    for i in (0..0x52).step_by(2) {
        d7 ^= u16::from_be_bytes([blk[i], blk[i + 1]]);
        let carry = d7 & 1;
        d7 >>= 1;
        if carry != 0 {
            d7 ^= 0x8810;
        }
    }
    Some(d7)
}

fn sonic_3_knuckles_with_card(
    s: &[u8],
    before: Option<&Memory>,
) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>, Memory) {
    const ZONES: [&str; 14] = [
        "Angel Island", "Hydrocity", "Marble Garden", "Carnival Night", "IceCap",
        "Launch Base", "Mushroom Hill", "Flying Battery", "Sandopolis", "Lava Reef",
        "Hidden Palace", "Sky Sanctuary", "Death Egg", "Doomsday",
    ];
    const HEROES: [&str; 4] = ["Sonic & Tails", "Sonic", "Tails", "Knuckles"];
    const EMERALD_SPEC: [(&str, u32); 7] = [
        ("G", 0x4CC868), ("Y", 0xF0D048), ("B", 0x5298F0), ("P", 0xB06CE8),
        ("W", 0xE8ECEF), ("R", 0xE85858), ("C", 0x58D8E8),
    ];

    let read_blk = |logical_off: usize, odd: bool| -> Option<[u8; 0x54]> {
        let mut blk = [0u8; 0x54];
        if odd {
            if s.len() < 2 * (logical_off + 0x54) {
                return None;
            }
            for (k, dst) in blk.iter_mut().enumerate() {
                *dst = s[2 * (logical_off + k) + 1];
            }
        } else {
            blk.copy_from_slice(s.get(logical_off..logical_off + 0x54)?);
        }
        if u16::from_be_bytes([blk[0x50], blk[0x51]]) != 0x4244 {
            return None;
        }
        let stored = u16::from_be_bytes([blk[0x52], blk[0x53]]);
        (s3k_checksum(&blk) == Some(stored)).then_some(blk)
    };

    let Some(blk) = read_blk(0x140, true)
        .or_else(|| read_blk(0x196, true))
        .or_else(|| read_blk(0x140, false))
        .or_else(|| read_blk(0x196, false))
    else {
        return (None, None, Memory::default());
    };

    let slot = |i: usize| -> Option<&[u8]> {
        let sl = &blk[i * 10..(i + 1) * 10];
        if sl[0] & 0x80 != 0 {
            return None;
        }
        let status = sl[0] & 0x7F;
        let char_id = sl[2] >> 4;
        let zone = sl[3];
        let max_zone = if char_id == 3 { 11 } else { 13 };
        let em = u16::from_be_bytes([sl[6], sl[7]]);
        let lives = sl[8];
        let continues = sl[9];
        (status <= 3 && char_id <= 3 && zone <= max_zone && (em & 3) == 0 && lives <= 99 && continues <= 99).then_some(sl)
    };

    let valid: Vec<(usize, u32)> = (0..8).filter_map(|i| slot(i).map(|sl| (i, print(sl)))).collect();
    let memory = pick(&valid, 8, before);
    let Some(chosen) = memory.current else {
        return (None, None, memory);
    };
    let Some(sl) = slot(chosen) else {
        return (None, None, memory);
    };

    let status = sl[0] & 0x7F;
    let char_id = (sl[2] >> 4) as usize;
    let zone = sl[3];
    let zones_total = if char_id == 3 { 12u8 } else { 14u8 };
    let cleared = status >= 1;
    let em = u16::from_be_bytes([sl[6], sl[7]]);
    let mut states = [0u8; 7];
    for (e, dst) in states.iter_mut().enumerate() {
        *dst = ((em >> (14 - 2 * e)) & 3) as u8;
    }
    let chaos = states.iter().filter(|&&st| st >= 1).count() as u8;
    let super_emeralds = states.iter().filter(|&&st| st == 3).count() as u8;
    let lives = sl[8];
    let continues = sl[9];

    let progress = Progress::Emeralds {
        hero: HEROES[char_id],
        zone,
        zones_total,
        chaos,
        super_emeralds,
        cleared,
    };

    let items = EMERALD_SPEC
        .iter()
        .enumerate()
        .map(|(i, &(code, col))| crate::case_knows_card::CheckItem {
            code,
            got: if super_emeralds > 0 { states[i] == 3 } else { states[i] >= 1 },
            color: Some(col),
        })
        .collect();
    let mut stats = vec![("Lives", lives.to_string())];
    if continues > 0 {
        stats.push(("Continues", continues.to_string()));
    }
    if !cleared {
        stats.push(("Place", ZONES[zone as usize].to_string()));
    }
    let slot_label = (valid.len() > 1).then(|| format!("File {}", chosen + 1));
    let card = crate::case_knows_card::ProgressCard::new(
        slot_label,
        progress.parts(),
        None,
        vec![
            crate::case_knows_card::CardSection::Checklist {
                title: Some("Emeralds"),
                items,
                style: crate::case_knows_card::CheckStyle::Medallions,
            },
            crate::case_knows_card::CardSection::ProgressBar {
                label: "Zones",
                done: if cleared { zones_total as u16 } else { (zone + 1).min(zones_total) as u16 },
                of: zones_total as u16,
                detail: None,
            },
            crate::case_knows_card::CardSection::Stats(stats),
        ],
    );
    (Some(progress), Some(card), memory)
}

/// Decodes Castlevania: Aria of Sorrow's custom 8-byte name alphabet.
fn aos_text(bytes: &[u8]) -> Option<String> {
    let mut out = String::new();
    for &b in bytes {
        let ch = match b {
            0x00 => break,
            0x02..=0x1B => (b'A' + (b - 0x02)) as char,
            0x1C => '@',
            0x1D => '.',
            0x1E => '-',
            0x1F => '\'',
            0x20 => '!',
            0x23 => ' ',
            0x24..=0x2D => (b'0' + (b - 0x24)) as char,
            _ => return None,
        };
        out.push(ch);
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Castlevania: Aria of Sorrow (GBA 32 KiB SRAM, `cvaos-decomp`): no native checksum; guarded by the
/// `"CASTLEVANIA2-010"` signature, clean lock bit, custom-charmap name validation, 4 mirrored
/// `SaveData_StoreHeaderSummary` fields (level, character, gold, `saveUnused`), valid nibble flags
/// (`0x00`/`0x01`/`0x10`/`0x11` for Normal/Hard and Cleared), and valid slot link bounds.
fn aria_of_sorrow_with_card(
    s: &[u8],
    before: Option<&Memory>,
) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>, Memory) {
    if s.len() < 0x8000 || &s[..16] != b"CASTLEVANIA2-010" {
        return (None, None, Memory::default());
    }
    let lock_bits = s[0x10];
    let slot = |u: usize| -> Option<&[u8]> {
        if (lock_bits & (1 << (u * 2))) != 0 {
            return None;
        }
        let base = 0x10 + u * 0x8F8;
        let sub = s.get(base..base + 0x47C)?;
        let souls = u16le(sub, 0x008);
        let ch_st = sub[0x00A];
        let unused_st = sub[0x00B];
        let lv_st = sub[0x01D];
        let hp = i16::from_le_bytes([sub[0x01E], sub[0x01F]]);
        let hp_max = u16le(sub, 0x022);
        let gold_st = u32le(sub, 0x034);
        let lv_hd = sub[0x19C];
        let clear_diff = sub[0x19D];
        let link_src = sub[0x19E];
        let link_dst = sub[0x19F];
        let ch_hd = sub[0x1A0];
        let unused_hd = sub[0x1A1];
        let map_tenths = u16le(sub, 0x1A2);
        let gold_hd = u32le(sub, 0x1A4);
        let frames = u32le(sub, 0x1A8);
        if lv_st != lv_hd || ch_st != ch_hd || gold_st != gold_hd || unused_st != unused_hd {
            return None;
        }
        if (clear_diff & 0x0F) > 1 || (clear_diff >> 4) > 1 || link_src > 6 || link_dst > 6 {
            return None;
        }
        if frames == 0
            || !(1..=99).contains(&lv_st)
            || ch_st > 1
            || gold_st > 9_999_999
            || map_tenths > 1000
            || souls > 112
            || hp < 0
            || !(1..=9999).contains(&hp_max)
            || (hp as u16) > hp_max
            || (frames / 216_000) > 999
        {
            return None;
        }
        aos_text(&sub[0x190..0x198])?;
        Some(sub)
    };

    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| slot(i).map(|sub| (i, print(sub)))).collect();
    let memory = pick(&valid, 3, before);
    let Some(chosen) = memory.current else {
        return (None, None, memory);
    };
    let Some(sub) = slot(chosen) else {
        return (None, None, memory);
    };

    let souls = u16le(sub, 0x008);
    let hero = if sub[0x00A] == 1 { "Julius" } else { "Soma" };
    let level = sub[0x01D];
    let hp = i16::from_le_bytes([sub[0x01E], sub[0x01F]]) as u16;
    let hp_max = u16le(sub, 0x022);
    let gold = u32le(sub, 0x034);
    let clear_diff = sub[0x19D];
    let cleared = (clear_diff & 0x0F) != 0;
    let hard = (clear_diff >> 4) != 0;
    let map_tenths = u16le(sub, 0x1A2);
    let total_min = u32le(sub, 0x1A8) / 3600;
    let hours = (total_min / 60) as u16;
    let minutes = (total_min % 60) as u8;

    let progress = Progress::Castle {
        hero,
        level: Some(level),
        map_tenths,
        souls: Some((souls, 112)),
        cleared,
        hours,
        minutes,
    };

    let mut stats = vec![
        ("HP", format!("{hp}/{hp_max}")),
        ("Gold", crate::case_knows_card::format_thousands(gold)),
    ];
    if hard {
        stats.push(("Mode", "Hard".into()));
    }
    if cleared {
        stats.push(("Status", "Cleared".into()));
    }
    let slot_label = (valid.len() > 1).then(|| format!("File {}", chosen + 1));
    let card = crate::case_knows_card::ProgressCard::new(
        slot_label,
        progress.parts(),
        Some((hours, minutes)),
        vec![
            crate::case_knows_card::CardSection::ProgressBar {
                label: "Castle",
                done: map_tenths,
                of: 1000,
                detail: Some(format!("{}.{}%", map_tenths / 10, map_tenths % 10)),
            },
            crate::case_knows_card::CardSection::ProgressBar {
                label: "Souls",
                done: souls,
                of: 112,
                detail: None,
            },
            crate::case_knows_card::CardSection::Stats(stats),
        ],
    );
    (Some(progress), Some(card), memory)
}

/// Super Mario World 2: Yoshi's Island (SNES Super FX SRAM, 32 KiB or 64 KiB `.srm`;
/// `yoshisisland-disassembly` `$08:DE83` & `$10:8040`): 3 primary slots (`0x7C00`, `0x7C68`, `0x7CD0`)
/// and 3 backup slots (`0x7D38`, `0x7DA0`, `0x7E08`), each 104 bytes with checksum `0x7777 - sum_u16le`.
pub(crate) fn yoshi_checksum(slot: &[u8]) -> Option<u16> {
    if slot.len() < 0x68 {
        return None;
    }
    let mut sum = 0u16;
    for i in (0..0x68).step_by(2) {
        sum = sum.wrapping_add(u16le(slot, i));
    }
    Some(0x7777u16.wrapping_sub(sum))
}

fn yoshis_island_with_card(
    s: &[u8],
    before: Option<&Memory>,
) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>, Memory) {
    if s.len() < 0x8000 {
        return (None, None, Memory::default());
    }
    let check_copy = |off: usize, csum_off: usize| -> Option<&[u8]> {
        let sl = &s[off..off + 0x68];
        if yoshi_checksum(sl) != Some(u16le(s, csum_off)) {
            return None;
        }
        if sl[0] > 99 {
            return None;
        }
        let mut beaten = 0u8;
        let mut any_score = false;
        for w in 0..6 {
            for st in 0..9 {
                let b = sl[3 + w * 12 + st];
                let score = b & 0x7F;
                if score > 100 {
                    return None;
                }
                if b & 0x80 != 0 {
                    beaten += 1;
                }
                if score > 0 {
                    any_score = true;
                }
            }
        }
        (beaten > 0 || any_score).then_some(sl)
    };

    let slot = |i: usize| -> Option<&[u8]> {
        check_copy(0x7C00 + i * 0x68, 0x7E70 + i * 2)
            .or_else(|| check_copy(0x7D38 + i * 0x68, 0x7E76 + i * 2))
    };

    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| slot(i).map(|sl| (i, print(sl)))).collect();
    let memory = pick(&valid, 3, before);
    let Some(chosen) = memory.current else {
        return (None, None, memory);
    };
    let Some(sl) = slot(chosen) else {
        return (None, None, memory);
    };

    let lives = sl[0];
    let mut beaten = 0u8;
    let mut perfect = 0u8;
    let mut worlds = 0u8;
    for w in 0..6 {
        let mut world_active = false;
        for st in 0..9 {
            let b = sl[3 + w * 12 + st];
            if b != 0 {
                world_active = true;
            }
            if b & 0x80 != 0 {
                beaten += 1;
            }
            if (b & 0x7F) == 100 {
                perfect += 1;
            }
        }
        if world_active {
            worlds += 1;
        }
    }
    worlds = worlds.clamp(1, 6);

    let progress = Progress::Stages {
        done: beaten,
        of: 54,
        perfect,
    };
    let slot_label = (valid.len() > 1).then(|| format!("File {}", chosen + 1));
    let card = crate::case_knows_card::ProgressCard::new(
        slot_label,
        progress.parts(),
        None,
        vec![
            crate::case_knows_card::CardSection::ProgressBar { label: "Stages", done: beaten as u16, of: 54, detail: None },
            crate::case_knows_card::CardSection::ProgressBar { label: "100-Point Stages", done: perfect as u16, of: 54, detail: None },
            crate::case_knows_card::CardSection::Stats(vec![
                ("Worlds", format!("{worlds}/6")),
                ("Lives", lives.to_string()),
            ]),
        ],
    );
    (Some(progress), Some(card), memory)
}

/// Decodes a Secret of Mana character name (6 bytes).
fn som_text(bytes: &[u8]) -> Option<String> {
    let mut out = String::new();
    for &b in bytes {
        let ch = match b {
            0x00 | 0xFF => break,
            0x80 => ' ',
            0x9B..=0xB4 => (b'A' + (b - 0x9B)) as char,
            0xB5..=0xCE => (b'a' + (b - 0xB5)) as char,
            0xD7..=0xE0 => (b'0' + (b - 0xD7)) as char,
            0xE1 => '!',
            0xE2 => '?',
            0xE3 => '.',
            0xE4 => ',',
            0xE5 => '-',
            0xE7 => '\'',
            _ => return None,
        };
        out.push(ch);
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| shown_name(trimmed))
}

/// Secret of Mana (SNES 8 KiB SRAM, `$C7:5CDC`): 4 slots of `0x400` bytes mirrored in `0x1000..0x1FFF`,
/// each guarded by sentinels `0xC5` (`+0x00`) and `0x3A` (`+0x2BB`) and the 16-bit byte sum over `0x03..0x2BB`.
fn secret_of_mana_with_card(
    s: &[u8],
    before: Option<&Memory>,
) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>, Memory) {
    const SEED_BITS: [(usize, u8, &str, u32); 8] = [
        (0xCB, 4, "W", 0x5298F0),
        (0xCB, 0, "E", 0xC89658),
        (0xCC, 4, "Wi", 0x68D080),
        (0xCC, 0, "F", 0xE85858),
        (0xCD, 4, "I", 0x78D8F0),
        (0xCD, 0, "L", 0xF0DC60),
        (0xCE, 4, "M", 0xB078F0),
        (0xCE, 0, "D", 0x4CC868),
    ];
    const DEFAULTS: [&str; 3] = ["Boy", "Girl", "Sprite"];

    if s.len() < 0x2000 {
        return (None, None, Memory::default());
    }
    let check_copy = |base: usize| -> Option<&[u8]> {
        let sl = &s[base..base + 0x400];
        if sl[0x00] != 0xC5 || sl[0x2BB] != 0x3A {
            return None;
        }
        let sum = sl[0x03..0x2BB].iter().fold(0u16, |a, &b| a.wrapping_add(b as u16));
        (sum == u16le(sl, 0x01)).then_some(sl)
    };
    let slot = |i: usize| -> Option<&[u8]> { check_copy(i * 0x400).or_else(|| check_copy((i + 4) * 0x400)) };

    let som_print = |sl: &[u8]| -> u32 {
        // Exclude the checksum (0x01..0x03) and shared global save counter (0x2B8) so saving into
        // another slot never alters an untouched slot's fingerprint.
        let mut copy = [0u8; 0x400];
        copy.copy_from_slice(sl);
        copy[0x01..0x03].fill(0);
        copy[0x2B8] = 0;
        print(&copy)
    };
    let valid: Vec<(usize, u32)> = (0..4).filter_map(|i| slot(i).map(|sl| (i, som_print(sl)))).collect();
    let mut memory = pick(&valid, 4, before);
    // Secret of Mana records the per-slot and total save counters at 0x2B7 / 0x2B8; when a single valid
    // slot matches the latest total save count, it takes precedence over the diff heuristic.
    if valid.len() > 1 {
        let newest: Vec<usize> = valid
            .iter()
            .filter_map(|&(i, _)| {
                let sl = slot(i)?;
                (sl[0x2B8] > 0 && sl[0x2B7] == sl[0x2B8]).then_some(i)
            })
            .collect();
        if newest.len() == 1 {
            memory.current = Some(newest[0]);
        }
    }
    let Some(chosen) = memory.current else {
        return (None, None, memory);
    };
    let Some(sl) = slot(chosen) else {
        return (None, None, memory);
    };

    let mut members = Vec::new();
    for i in 0..3 {
        if i > 0 && (sl[0x283 + i * 6] & 1) == 0 {
            continue;
        }
        let p = 0x103 + i * 0x80;
        let level = sl[p + 1].saturating_add(1);
        if !(1..=99).contains(&level) {
            if i == 0 {
                return (None, None, memory);
            }
            continue;
        }
        let cur_hp = u16le(sl, p + 2);
        let max_hp = u16le(sl, p + 4);
        let hp = ((1..=999).contains(&max_hp) && cur_hp <= max_hp).then_some((cur_hp, max_hp));
        let name = som_text(&sl[0x03 + i * 0x0C..0x09 + i * 0x0C]).unwrap_or_else(|| DEFAULTS[i].to_string());
        members.push(crate::case_knows_card::PartyMember {
            name,
            level,
            hp,
            is_egg: false,
            icon_index: None,
        });
    }

    let seed_items: Vec<crate::case_knows_card::CheckItem> = SEED_BITS
        .iter()
        .map(|&(off, bit, code, col)| crate::case_knows_card::CheckItem {
            code,
            got: ((sl[off] >> bit) & 1) != 0,
            color: Some(col),
        })
        .collect();
    let seeds = seed_items.iter().filter(|it| it.got).count() as u8;
    let gp = (sl[0x6D] as u32) | ((sl[0x6E] as u32) << 8) | ((sl[0x6F] as u32) << 16);
    let slot_saves = sl[0x2B7];

    let lead = members.first().map(|m| (m.name.clone(), m.level));
    let progress = Progress::ManaSeeds { seeds, lead };

    let mut sections = Vec::new();
    if !members.is_empty() {
        sections.push(crate::case_knows_card::CardSection::Party(members));
    }
    sections.push(crate::case_knows_card::CardSection::Checklist {
        title: Some("Mana Seeds"),
        items: seed_items,
        style: crate::case_knows_card::CheckStyle::Medallions,
    });
    let mut stats = Vec::new();
    if gp <= 9_999_999 {
        stats.push(("GP", crate::case_knows_card::format_thousands(gp)));
    }
    if slot_saves > 0 {
        stats.push(("Saves", slot_saves.to_string()));
    }
    if !stats.is_empty() {
        sections.push(crate::case_knows_card::CardSection::Stats(stats));
    }
    let slot_label = (valid.len() > 1).then(|| format!("File {}", chosen + 1));
    let card = crate::case_knows_card::ProgressCard::new(slot_label, progress.parts(), None, sections);
    (Some(progress), Some(card), memory)
}

/// The Legend of Zelda (NES 8 KiB PRG-RAM, `zelda1-disassembly` `CalculateFileAChecksum`):
/// 3 slots validated by `0x5A` (`0x51E + s`), `0xA5` (`0x521 + s`), active flag (`0x512 + s != 0`),
/// and the big-endian 16-bit byte sum over all 436 slot bytes stored at `0x524 + s * 2`.
pub(crate) fn zelda1_checksum(s: &[u8], slot: usize) -> Option<u16> {
    if slot >= 3 || s.len() < 0x524 {
        return None;
    }
    let mut sum = 0u16;
    for &b in &s[0x002 + slot * 8..0x00A + slot * 8] {
        sum = sum.wrapping_add(b as u16);
    }
    for &b in &s[0x01A + slot * 0x28..0x042 + slot * 0x28] {
        sum = sum.wrapping_add(b as u16);
    }
    for &b in &s[0x092 + slot * 0x180..0x212 + slot * 0x180] {
        sum = sum.wrapping_add(b as u16);
    }
    for &at in &[0x512 + slot, 0x515 + slot, 0x518 + slot, 0x51B + slot] {
        sum = sum.wrapping_add(s[at] as u16);
    }
    Some(sum)
}

fn zelda_1_with_card(
    s: &[u8],
    before: Option<&Memory>,
) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>, Memory) {
    if s.len() < 0x2000 {
        return (None, None, Memory::default());
    }
    let slot_ok = |i: usize| -> Option<u32> {
        if s[0x51E + i] != 0x5A || s[0x521 + i] != 0xA5 || s[0x512 + i] == 0 {
            return None;
        }
        let stored = u16::from_be_bytes([s[0x524 + i * 2], s[0x525 + i * 2]]);
        if zelda1_checksum(s, i) != Some(stored) {
            return None;
        }
        let items = 0x01A + i * 0x28;
        let max_hearts = (s[items + 0x18] >> 4) + 1;
        let quest = s[0x51B + i];
        let sword = s[items];
        if !(3..=16).contains(&max_hearts) || quest > 1 || sword > 3 {
            return None;
        }
        let mut fp = print(&s[items..items + 0x28]);
        fp ^= print(&s[0x092 + i * 0x180..0x212 + i * 0x180]).rotate_left(7);
        fp ^= ((s[0x518 + i] as u32) << 8) | (quest as u32);
        Some(fp.max(1))
    };

    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| slot_ok(i).map(|fp| (i, fp))).collect();
    let memory = pick(&valid, 3, before);
    let Some(chosen) = memory.current else {
        return (None, None, memory);
    };
    if slot_ok(chosen).is_none() {
        return (None, None, memory);
    }

    let items = 0x01A + chosen * 0x28;
    let sword = s[items];
    let rupees = s[items + 0x16];
    let max_hearts = (s[items + 0x18] >> 4) + 1;
    let triforce_bits = s[items + 0x1A];
    let pieces = triforce_bits.count_ones() as u8;
    let deaths = s[0x518 + chosen];
    let second_quest = s[0x51B + chosen] == 1;

    let progress = Progress::Triforce {
        pieces,
        hearts: max_hearts,
        second_quest,
    };

    const CODES: [&str; 8] = ["1", "2", "3", "4", "5", "6", "7", "8"];
    let triforce_items = (0..8usize)
        .map(|bit| crate::case_knows_card::CheckItem {
            code: CODES[bit],
            got: (triforce_bits >> bit) & 1 != 0,
            color: Some(0xE8C840),
        })
        .collect();
    let mut stats = vec![("Quest", if second_quest { "2nd Quest".into() } else { "1st Quest".into() })];
    match sword {
        1 => stats.push(("Sword", "Wooden".into())),
        2 => stats.push(("Sword", "White".into())),
        3 => stats.push(("Sword", "Magical".into())),
        _ => {}
    }
    stats.push(("Rupees", rupees.to_string()));
    stats.push(("Deaths", deaths.to_string()));

    let slot_label = (valid.len() > 1).then(|| format!("File {}", chosen + 1));
    let card = crate::case_knows_card::ProgressCard::new(
        slot_label,
        progress.parts(),
        None,
        vec![
            crate::case_knows_card::CardSection::Hearts {
                current_quarters: None,
                max_hearts,
                cap_hearts: 16,
            },
            crate::case_knows_card::CardSection::Checklist {
                title: Some("Triforce"),
                items: triforce_items,
                style: crate::case_knows_card::CheckStyle::Badges,
            },
            crate::case_knows_card::CardSection::Stats(stats),
        ],
    );
    (Some(progress), Some(card), memory)
}

fn bcd_byte(b: u8) -> Option<u8> {
    let hi = b >> 4;
    let lo = b & 0x0F;
    (hi <= 9 && lo <= 9).then_some(hi * 10 + lo)
}

/// Super Mario Land 2: 6 Golden Coins (GB 8 KiB SRAM, `marioland2` `UnknownCall_28EC`):
/// 3 pipe slots of `0x50` bytes at `0x0000`, `0x0050`, `0x00A0`, each guarded by magic `12 34 56 78`
/// at `+0x46..+0x4A` and the 8-bit sum of bytes `0x00..=0x44` at `+0x45` (empty slots intentionally fail).
fn mario_land_2_with_card(
    s: &[u8],
    before: Option<&Memory>,
) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>, Memory) {
    const COIN_OFFS: [(usize, &str); 6] = [
        (0x0D, "T"), (0x11, "S"), (0x16, "M"), (0x19, "P"), (0x1F, "Ma"), (0x25, "Tu"),
    ];
    if s.len() < 0x2000 {
        return (None, None, Memory::default());
    }
    let slot = |i: usize| -> Option<&[u8]> {
        let sl = &s[i * 0x50..(i + 1) * 0x50];
        if sl[0x46..0x4A] != [0x12, 0x34, 0x56, 0x78] {
            return None;
        }
        if !sl[0x00..=0x44].iter().any(|&b| b != 0) {
            return None;
        }
        let sum = sl[0x00..=0x44].iter().fold(0u8, |a, &b| a.wrapping_add(b));
        if sum != sl[0x45] {
            return None;
        }
        let _coins_lo = bcd_byte(sl[0x40])?;
        let coins_hi = bcd_byte(sl[0x41])?;
        let stages = bcd_byte(sl[0x42])?;
        let lives = bcd_byte(sl[0x43])?;
        (coins_hi <= 9 && stages <= 32 && lives <= 99).then_some(sl)
    };

    let valid: Vec<(usize, u32)> = (0..3).filter_map(|i| slot(i).map(|sl| (i, print(sl)))).collect();
    let memory = pick(&valid, 3, before);
    let Some(chosen) = memory.current else {
        return (None, None, memory);
    };
    let Some(sl) = slot(chosen) else {
        return (None, None, memory);
    };

    let stages = bcd_byte(sl[0x42]).unwrap_or(0);
    let lives = bcd_byte(sl[0x43]).unwrap_or(0);
    let coin_items: Vec<crate::case_knows_card::CheckItem> = COIN_OFFS
        .iter()
        .map(|&(off, code)| crate::case_knows_card::CheckItem {
            code,
            got: (sl[off] & 0x80) != 0,
            color: Some(0xF0C030),
        })
        .collect();
    let coins = coin_items.iter().filter(|it| it.got).count() as u8;

    let mut stats = vec![("Lives", lives.to_string())];
    if let (Some(lo), Some(hi)) = (bcd_byte(sl[0x40]), bcd_byte(sl[0x41])) {
        let total_coins = hi as u16 * 100 + lo as u16;
        if total_coins <= 999 {
            stats.push(("Coins", total_coins.to_string()));
        }
    }

    let progress = Progress::GoldenCoins { coins, stages };
    let slot_label = (valid.len() > 1).then(|| format!("File {}", chosen + 1));
    let card = crate::case_knows_card::ProgressCard::new(
        slot_label,
        progress.parts(),
        None,
        vec![
            crate::case_knows_card::CardSection::Checklist {
                title: Some("Golden Coins"),
                items: coin_items,
                style: crate::case_knows_card::CheckStyle::Badges,
            },
            crate::case_knows_card::CardSection::ProgressBar { label: "Stages", done: stages as u16, of: 32, detail: None },
            crate::case_knows_card::CardSection::Stats(stats),
        ],
    );
    (Some(progress), Some(card), memory)
}

/// Advance Wars (GBA 64 KiB flash, 16 rotating 4 KiB sectors): `"wars"` magic at `0xF000`, sector
/// type marker `0x0518` at `+0x50`, checksum `(lo = (sum + 0xFF) & 0xFF, hi = !lo)` at `+0x06`,
/// picking the valid profile sector with the highest `save_count` (`+0x08`).
pub(crate) fn aw_checksum(sec: &[u8]) -> Option<u16> {
    if sec.len() < 0x1000 {
        return None;
    }
    let mut sum = 0u32;
    for (idx, &b) in sec[..0x1000].iter().enumerate() {
        if idx != 6 && idx != 7 {
            sum += b as u32;
        }
    }
    let lo = ((sum + 0xFF) & 0xFF) as u16;
    let hi = ((!(sum + 0xFF)) & 0xFF) as u16;
    Some((hi << 8) | lo)
}

fn advance_wars_with_card(s: &[u8]) -> (Option<Progress>, Option<crate::case_knows_card::ProgressCard>) {
    const COLORS: [&str; 6] = ["Gray", "Opal", "Jade", "Ebon", "Rose", "Gold"];
    const ANIMALS: [&str; 16] = [
        "Rat", "Hen", "Hare", "Cat", "Dog", "Ape", "Ram", "Topi",
        "Steed", "Wolf", "Bull", "Puma", "Bear", "Tiger", "Lion", "Dragon",
    ];
    if s.len() < 0x10000 || &s[0xF000..0xF004] != b"wars" {
        return (None, None);
    }
    let mut best: Option<(u32, &[u8])> = None;
    for i in 0..16usize {
        let sec = &s[i * 0x1000..(i + 1) * 0x1000];
        if u16le(sec, 0x50) != 0x0518 {
            continue;
        }
        if aw_checksum(sec) != Some(u16le(sec, 0x06)) {
            continue;
        }
        let sc = u32le(sec, 0x08);
        if best.is_none_or(|(prev, _)| sc > prev) {
            best = Some((sc, sec));
        }
    }
    let Some((_, sec)) = best else {
        return (None, None);
    };

    let progression = sec[0x38F];
    if progression > 4 {
        return (None, None);
    }
    let points = u32le(sec, 0x386);
    if points > 9999 {
        return (None, None);
    }
    let idx = (points / 20).min(95) as usize;
    let rank_num = (96 - idx) as u8;
    let rank_name = format!("{} {}", COLORS[idx % 6], ANIMALS[idx / 6]);

    let coins = u16le(sec, 0x382);
    let ft_cleared = sec[0x536..0x544].iter().filter(|&&b| b <= 4).count() as u8;
    let camp_cleared = (0..34)
        .filter(|&m| sec[0x422 + m * 4..0x422 + m * 4 + 3].iter().any(|&b| b <= 5))
        .count() as u8;
    let war_room = (0..20)
        .filter(|&m| u16le(sec, 0x52 + m * 0x28 + 2) > 0)
        .count() as u8;
    let cos = (sec[0x560].count_ones() + (sec[0x561] & 0x0B).count_ones()) as u8;
    let missions = if progression >= 2 { camp_cleared } else { ft_cleared };

    let progress = Progress::WarRoom {
        rank_num,
        rank_name: rank_name.clone(),
        progression,
        missions,
        war_room,
        cos,
        coins: coins.min(9999),
    };

    let first_bar = if progression >= 2 {
        crate::case_knows_card::CardSection::ProgressBar { label: "War Room", done: war_room as u16, of: 20, detail: None }
    } else {
        crate::case_knows_card::CardSection::ProgressBar { label: "Field Training", done: ft_cleared as u16, of: 14, detail: None }
    };
    let camp_stat = match progression {
        4 => "Advance Clear".to_string(),
        3 => "Cleared".to_string(),
        2 => format!("{camp_cleared} cleared"),
        _ => format!("{ft_cleared}/14"),
    };
    let mut stats = vec![
        ("Rank", format!("#{rank_num} {rank_name}")),
        ("Campaign", camp_stat),
    ];
    if coins <= 9999 {
        stats.push(("Coins", coins.to_string()));
    }
    let card = crate::case_knows_card::ProgressCard::new(
        None,
        progress.parts(),
        None,
        vec![
            first_bar,
            crate::case_knows_card::CardSection::ProgressBar { label: "COs", done: cos as u16, of: 11, detail: None },
            crate::case_knows_card::CardSection::Stats(stats),
        ],
    );
    (Some(progress), Some(card))
}

#[cfg(test)]
pub(crate) mod tests {
    //! Saves made here byte by byte, as each game writes them (no one's real save is in the repository).
    use super::*;

    fn release_of(kind: Kind, lang: Lang) -> &'static Release {
        RELEASES.iter().find(|r| r.kind == kind && r.lang == lang).unwrap()
    }

    /// Letters in the Game Boy table: capitals, small letters and the terminator.
    fn gb_text(s: &str, len: usize) -> Vec<u8> {
        let mut out: Vec<u8> = s
            .chars()
            .map(|c| match c {
                'A'..='Z' => 0x80 + (c as u8 - b'A'),
                'a'..='z' => 0xA0 + (c as u8 - b'a'),
                '0'..='9' => 0xF6 + (c as u8 - b'0'),
                'Ä' => 0xC0,
                'Ü' => 0xC2,
                '.' => 0xE8,
                '\'' => 0xE0,
                '-' => 0xE3,
                ' ' => 0x7F,
                _ => panic!("{c}"),
            })
            .collect();
        out.push(0x50);
        out.resize(len, 0x50);
        out
    }

    fn gba_text(s: &str, len: usize) -> Vec<u8> {
        let mut out: Vec<u8> = s
            .chars()
            .map(|c| match c {
                'A'..='Z' => 0xBB + (c as u8 - b'A'),
                'a'..='z' => 0xD5 + (c as u8 - b'a'),
                'Ä' => 0xF1,
                'Ü' => 0xF3,
                '.' => 0xAD,
                '-' => 0xAE,
                _ => panic!("{c}"),
            })
            .collect();
        out.push(0xFF);
        out.resize(len, 0xFF);
        out
    }

    /// A Red/Blue/Yellow save: `team` as (name, level), the badges' bits, the clock.
    pub(crate) fn gen1_save(team: &[(&str, u8)], badges: u8, (h, m): (u8, u8)) -> Vec<u8> {
        let mut s = vec![0u8; 0x8000];
        s[0x2598..0x2598 + 11].copy_from_slice(&gb_text("ASH", 11));
        s[0x2602] = badges;
        s[0x2CED] = h;
        s[0x2CEF] = m;
        s[0x2CF0] = 30;
        let p = 0x2F2C;
        s[p] = team.len() as u8;
        for (i, (name, level)) in team.iter().enumerate() {
            s[p + 1 + i] = 0xB4; // Charizard's index; the line doesn't need it
            s[p + 8 + i * 44 + 0x21] = *level;
            s[p + 8 + i * 44 + 0x03] = *level;
            s[p + 0x152 + i * 11..p + 0x152 + (i + 1) * 11].copy_from_slice(&gb_text(name, 11));
        }
        s[p + 1 + team.len()] = 0xFF;
        let sum = s[0x2598..0x3523].iter().fold(0u8, |a, b| a.wrapping_add(*b));
        s[0x3523] = !sum;
        s
    }

    /// A Gold/Silver or Crystal save; `team` as (name, level, egg).
    pub(crate) fn gen2_save(crystal: bool, team: &[(&str, u8, bool)], (johto, kanto): (u8, u8), (h, m): (u16, u8)) -> Vec<u8> {
        let (time, badges, party, end, sum_at) = if crystal { (0x2052, 0x23E5, 0x2865, 0x2B82, 0x2D0D) } else { (0x2053, 0x23E4, 0x288A, 0x2D68, 0x2D69) };
        let mut s = vec![0u8; 0x8000];
        s[0x200B..0x200B + 11].copy_from_slice(&gb_text("GOLD", 11));
        s[time..time + 2].copy_from_slice(&h.to_be_bytes());
        s[time + 2] = m;
        s[badges] = johto;
        s[badges + 1] = kanto;
        s[party] = team.len() as u8;
        for (i, (name, level, egg)) in team.iter().enumerate() {
            s[party + 1 + i] = if *egg { 0xFD } else { 155 + i as u8 };
            s[party + 8 + i * 48 + 0x1F] = *level;
            let at = party + 8 + 6 * 48 + 6 * 11 + i * 11;
            s[at..at + 11].copy_from_slice(&gb_text(name, 11));
        }
        s[party + 1 + team.len()] = 0xFF;
        let sum = s[0x2009..=end].iter().fold(0u16, |a, b| a.wrapping_add(*b as u16));
        s[sum_at..sum_at + 2].copy_from_slice(&sum.to_le_bytes());
        s
    }

    /// A GBA Pokémon flash of 128 KiB: both copies written, the second (counter + 1) the newer unless `older_second`;
    /// `team` as (name, level, egg).
    pub(crate) fn gen3_save(kind: Kind, team: &[(&str, u8, bool)], badges: u8, (h, m): (u16, u8), counter: u32) -> Vec<u8> {
        let (count_at, flags, first_badge) = match kind {
            Emerald => (0x234, 0x1270, 0x867),
            RubySapphire => (0x234, 0x1220, 0x807),
            _ => (0x034, 0x0EE0, 0x820),
        };
        let mut small = vec![0u8; SECTOR_DATA];
        small[..8].copy_from_slice(&gba_text("MAY", 8));
        small[0x0E..0x10].copy_from_slice(&h.to_le_bytes());
        small[0x10] = m;
        let mut large = vec![0u8; 4 * SECTOR_DATA];
        large[count_at..count_at + 4].copy_from_slice(&(team.len() as u32).to_le_bytes());
        for (i, (name, level, egg)) in team.iter().enumerate() {
            let at = count_at + 4 + i * 100;
            let (pid, otid) = (0x1234_5678u32.wrapping_mul(i as u32 + 1), 0x0BAD_CAFEu32);
            large[at..at + 4].copy_from_slice(&pid.to_le_bytes());
            large[at + 4..at + 8].copy_from_slice(&otid.to_le_bytes());
            // The species in the growth part, the data scrambled as the game keeps it, with its checksum.
            let species: u16 = if *egg { 412 } else { 280 + i as u16 };
            let mut data = [0u8; 48];
            let g = [b"GAEM", b"GAME", b"GEAM", b"GEMA", b"GMAE", b"GMEA", b"AGEM", b"AGME", b"AEGM", b"AEMG", b"AMGE", b"AMEG", b"EGAM", b"EGMA", b"EAGM", b"EAMG", b"EMGA", b"EMAG", b"MGAE", b"MGEA", b"MAGE", b"MAEG", b"MEGA", b"MEAG"][(pid % 24) as usize]
                .iter()
                .position(|c| *c == b'G')
                .unwrap();
            data[g * 12..g * 12 + 2].copy_from_slice(&species.to_le_bytes());
            let sum = (0..24).fold(0u16, |a, k| a.wrapping_add(u16le(&data, k * 2)));
            large[at + 0x1C..at + 0x1E].copy_from_slice(&sum.to_le_bytes());
            for w in 0..12 {
                let v = u32le(&data, w * 4) ^ pid ^ otid;
                large[at + 0x20 + w * 4..at + 0x24 + w * 4].copy_from_slice(&v.to_le_bytes());
            }
            large[at + 0x08..at + 0x12].copy_from_slice(&gba_text(name, 10));
            large[at + 0x12] = 2;
            large[at + 0x13] = if *egg { 2 | 4 } else { 2 };
            large[at + 0x54] = *level;
        }
        for b in 0..badges as usize {
            let flag = first_badge + b;
            large[flags + flag / 8] |= 1 << (flag % 8);
        }
        let mut s = vec![0xFFu8; 0x20000];
        for (slot, c) in [(0usize, counter), (1, counter + 1)] {
            for k in 0..SECTORS {
                // The game rotates the sectors in a copy; the reader must follow their numbers.
                let id = (k + slot * 3) % SECTORS;
                let sector = &mut s[(slot * SECTORS + k) * SECTOR..(slot * SECTORS + k + 1) * SECTOR];
                sector.fill(0);
                match id {
                    0 => sector[..SECTOR_DATA].copy_from_slice(&small),
                    1..=4 => sector[..SECTOR_DATA].copy_from_slice(&large[(id - 1) * SECTOR_DATA..id * SECTOR_DATA]),
                    _ => {}
                }
                let sum = (0..SECTOR_DATA / 4).fold(0u32, |a, w| a.wrapping_add(u32le(sector, w * 4)));
                let sum = (sum as u16).wrapping_add((sum >> 16) as u16);
                sector[0xFF4..0xFF6].copy_from_slice(&(id as u16).to_le_bytes());
                sector[0xFF6..0xFF8].copy_from_slice(&sum.to_le_bytes());
                sector[0xFF8..0xFFC].copy_from_slice(&0x0801_2025u32.to_le_bytes());
                sector[0xFFC..0x1000].copy_from_slice(&c.to_le_bytes());
            }
        }
        s
    }

    /// Super Metroid's file `slot` among `files` (the others left empty), chosen last on the file select.
    pub(crate) fn metroid_save(slot: usize, (energy, reserve, missiles, supers, bombs): (u16, u16, u16, u16, u16), items: u16, beams: u16, (h, m): (u16, u16)) -> Vec<u8> {
        let mut s = vec![0u8; 0x2000];
        let at = [0x10, 0x66C, 0xCC8][slot];
        let mut put = |ram: usize, v: u16| s[at + ram - 0x09A2..at + ram - 0x09A2 + 2].copy_from_slice(&v.to_le_bytes());
        put(0x09A4, items);
        put(0x09A8, beams);
        put(0x09C4, energy);
        put(0x09C2, energy);
        put(0x09D4, reserve);
        put(0x09C8, missiles);
        put(0x09CC, supers);
        put(0x09D0, bombs);
        put(0x09DE, m);
        put(0x09E0, h);
        let sum = (0..0x65C / 2).fold(0u16, |a, w| a.wrapping_add(u16le(&s[at..], w * 2)));
        for (place, v) in [(2 * slot, sum), (8 + 2 * slot, !sum), (0x1FF0 + 2 * slot, sum), (0x1FF8 + 2 * slot, !sum)] {
            s[place..place + 2].copy_from_slice(&v.to_le_bytes());
        }
        s[0x1FEC..0x1FEE].copy_from_slice(&(slot as u16).to_le_bytes());
        s[0x1FEE..0x1FF0].copy_from_slice(&(!(slot as u16)).to_le_bytes());
        s
    }

    /// Metroid: Zero Mission's 32 KiB with `files` (slot, (energy, missiles, supers, bombs), beams, suit, difficulty,
    /// (h, m)); the record of the file saved last says `last`.
    pub(crate) fn zero_mission_save(files: &[(usize, (u16, u16, u8, u8), u8, u8, u8, (u8, u8))], last: Option<u8>) -> Vec<u8> {
        let mut s = vec![0xFFu8; 0x8000];
        for &(slot, (energy, missiles, supers, bombs), beams, suit, difficulty, (h, m)) in files {
            for at in [128 + slot * 4640, 14048 + slot * 4640] {
                let f = &mut s[at..at + 4640];
                f.fill(0);
                f[..16].copy_from_slice(b"ZERO_MISSION_010");
                f[60] = difficulty;
                f[79..95].copy_from_slice(b"Planet Zebes... ");
                f[412..414].copy_from_slice(&energy.to_le_bytes());
                f[414..416].copy_from_slice(&missiles.to_le_bytes());
                f[416] = supers;
                f[417] = bombs;
                f[424] = beams;
                f[426] = suit;
                f[508] = h;
                f[509] = m;
                f[592..608].copy_from_slice(b" - Samus Aran - ");
                f[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
                let sum = (0..4640 / 4).fold(0u32, |a, w| a.wrapping_add(u32le(f, w * 4)));
                f[16..20].copy_from_slice(&sum.to_le_bytes());
                f[20..24].copy_from_slice(&(!sum).to_le_bytes());
            }
        }
        if let Some(l) = last {
            let r = &mut s[28032..28032 + 64];
            r.fill(0);
            r[0] = 0x1E;
            r[22] = l;
            r[4..6].copy_from_slice(&u16::MAX.to_le_bytes());
            let sum = (0..32).fold(0u16, |a, w| a.wrapping_add(u16le(r, w * 2)));
            r[2..4].copy_from_slice(&sum.to_le_bytes());
            r[4..6].copy_from_slice(&(!sum).to_le_bytes());
        }
        s
    }

    #[test]
    fn zero_mission_counts_items_as_its_ending_does() {
        let r = release_of(ZeroMission, En);
        // Normal: 3 energy tanks, 15 missiles (3 tanks), 4 supers (2), 2 bombs (1); varia + hi-jump (2 suit bits);
        // long beam + charge (2 beam bits) and the bombs' bit: 3 + 3 + 2 + 1 + 2 + 2 + 1 = 14.
        let save = zero_mission_save(&[(1, (399, 15, 4, 2), 0b1000_0011, 0b0000_0101, 1, (2, 7))], Some(1));
        assert_eq!(line(&read(r, &save, None).0), "14% items · game clock 2:07");
        // Hard: an energy tank is 50 there.
        let hard = zero_mission_save(&[(0, (199, 4, 2, 1), 0, 0, 2, (0, 30))], Some(0));
        assert_eq!(line(&read(r, &hard, None).0), "7% items · game clock 0:30");
        // Two files: the record of the file saved last decides, not a guess.
        let two = zero_mission_save(&[(0, (99, 0, 0, 0), 0, 0, 1, (0, 5)), (2, (1299, 250, 30, 18), 0x9F, 0xFF, 1, (3, 0))], Some(2));
        assert_eq!(line(&read(r, &two, None).0), "100% items · game clock 3:00");
        let mut broken = two.clone();
        broken[28032 + 22] = 0;
        assert_eq!(read(r, &broken, None).0, None, "a record that fails its sum, and two files: nothing");
    }

    /// Super Mario 64's EEPROM with `files` (file, castle star bits, stars per course as given), both copies written.
    pub(crate) fn mario_64_save(files: &[(usize, u8, &[u8])]) -> Vec<u8> {
        let mut s = vec![0u8; 512];
        for &(i, castle, courses) in files {
            for c in [2 * i, 2 * i + 1] {
                let f = &mut s[c * 56..(c + 1) * 56];
                f[8..12].copy_from_slice(&((castle as u32) << 24 | 1).to_be_bytes());
                f[12..12 + courses.len()].copy_from_slice(courses);
                f[52..54].copy_from_slice(b"DA");
                let sum = f[..54].iter().fold(0u16, |a, b| a.wrapping_add(*b as u16));
                f[54..56].copy_from_slice(&sum.to_be_bytes());
            }
        }
        s
    }

    #[test]
    fn mario_64_counts_stars_as_its_file_select_does() {
        let r = release_of(Mario64, En);
        // Bob-omb Battlefield all 7, Whomp's Fortress 3 and its cannon bit (not a star), 2 castle stars.
        let save = mario_64_save(&[(0, 0b11, &[0x7F, 0x80 | 0b111])]);
        assert_eq!(line(&read(r, &save, None).0), "12 of 120 stars");
        // A damaged first copy: the second is used, as the game does.
        let mut one = save.clone();
        one[3] ^= 1;
        assert_eq!(line(&read(r, &one, None).0), "12 of 120 stars");
        // Both copies damaged: nothing.
        one[56 + 3] ^= 1;
        assert_eq!(read(r, &one, None).0, None);
        // The mupen64plus .srm starts with the EEPROM: the same.
        let mut srm = save.clone();
        srm.resize(0x48800, 0xFF);
        assert_eq!(line(&read(r, &srm, None).0), "12 of 120 stars");
    }

    /// Ocarina of Time's SRAM with `files` (slot, quest item bits, heart containers), each written to its slot and backup.
    pub(crate) fn ocarina_save(files: &[(usize, u32, u8)]) -> Vec<u8> {
        let mut s = vec![0u8; 0x8000];
        for &(i, quest, hearts) in files {
            for at in [0x20 + i * 0x1450, 0x20 + (i + 3) * 0x1450] {
                let f = &mut s[at..at + 0x1354];
                f[0x1C..0x22].copy_from_slice(b"ZELDAZ");
                f[0x2E..0x30].copy_from_slice(&((hearts as i16) * 16).to_be_bytes());
                f[0xA4..0xA8].copy_from_slice(&quest.to_be_bytes());
                f[0x24 + i] = b'L';
                let sum = (0..0x1354 / 2).filter(|w| w * 2 != 0x1352).fold(0u16, |a, w| a.wrapping_add(u16::from_be_bytes([f[w * 2], f[w * 2 + 1]])));
                f[0x1352..0x1354].copy_from_slice(&sum.to_be_bytes());
            }
        }
        s
    }

    #[test]
    fn ocarina_counts_stones_then_medallions() {
        let r = release_of(Ocarina, En);
        // Kokiri's Emerald and Goron's Ruby, 5 hearts.
        let child = ocarina_save(&[(1, 0b11 << 18, 5)]);
        assert_eq!(line(&read(r, &child, None).0), "2 of 3 spiritual stones · 5 hearts");
        // Adult: all stones, forest and fire medallions, 11 hearts; inside mupen64plus's .srm.
        let adult = ocarina_save(&[(0, 0b111 << 18 | 0b11, 11)]);
        let mut srm = vec![0xFFu8; 0x48800];
        srm[0x20800..0x28800].copy_from_slice(&adult);
        assert_eq!(line(&read(r, &srm, None).0), "2 of 6 medallions · 11 hearts");
        // An emulator that keeps the SRAM's words the other way round.
        let flipped: Vec<u8> = adult.chunks(4).flat_map(|w| w.iter().rev().copied()).collect();
        assert_eq!(line(&read(r, &flipped, None).0), "2 of 6 medallions · 11 hearts");
        // A damaged slot falls back to its backup; both damaged: nothing.
        let mut broken = adult.clone();
        broken[0x20 + 0x40] ^= 1;
        assert_eq!(line(&read(r, &broken, None).0), "2 of 6 medallions · 11 hearts");
        broken[0x20 + 3 * 0x1450 + 0x40] ^= 1;
        assert_eq!(read(r, &broken, None).0, None);
        // A real untouched SRAM (all 0xFF): nothing.
        assert_eq!(read(r, &vec![0xFFu8; 0x48800], None).0, None);
    }

    /// Paper Mario's flash: for each (physical save, file, count, frames, spirits, level) a save; the globals choose
    /// `last`.
    pub(crate) fn paper_mario_save(saves: &[(usize, u32, u32, u32, u8, u8)], last: Option<u32>) -> Vec<u8> {
        fn sign(b: &mut [u8]) {
            b[..16].copy_from_slice(b"Mario Story 006\0");
            b[0x30..0x34].copy_from_slice(&0u32.to_be_bytes());
            b[0x34..0x38].copy_from_slice(&u32::MAX.to_be_bytes());
            let sum = (0..b.len() / 4).fold(0u32, |a, w| a.wrapping_add(u32::from_be_bytes([b[w * 4], b[w * 4 + 1], b[w * 4 + 2], b[w * 4 + 3]])));
            b[0x30..0x34].copy_from_slice(&sum.to_be_bytes());
            b[0x34..0x38].copy_from_slice(&(!sum).to_be_bytes());
        }
        let mut s = vec![0xFFu8; 0x20000];
        for &(p, file, count, frames, spirits, level) in saves {
            let f = &mut s[p * 0x4000..p * 0x4000 + 0x1380];
            f.fill(0);
            f[0x38..0x3C].copy_from_slice(&file.to_be_bytes());
            f[0x3C..0x40].copy_from_slice(&count.to_be_bytes());
            f[0x12EC..0x12F0].copy_from_slice(&frames.to_be_bytes());
            f[0x12F0] = spirits;
            f[0x12F2] = level;
            sign(f);
        }
        if let Some(l) = last {
            for p in [6, 7] {
                let g = &mut s[p * 0x4000..p * 0x4000 + 0x80];
                g.fill(0);
                g[0x3C..0x40].copy_from_slice(&l.to_be_bytes());
                sign(g);
            }
        }
        s
    }

    #[test]
    fn paper_mario_reads_what_its_file_select_shows() {
        let r = release_of(PaperMario, En);
        // File 1 saved twice (the newer counts), file 0 once; the globals chose file 1. 12 h 03 min at 60 a second.
        let frames = (12 * 3600 + 3 * 60) * 60;
        let save = paper_mario_save(&[(0, 0, 5, 1000, 1, 3), (1, 1, 6, frames - 999_999, 2, 8), (2, 1, 9, frames, 3, 9)], Some(1));
        assert_eq!(line(&read(r, &save, None).0), "3 of 7 Star Spirits · Mario Lv. 9 · game clock 12:03");
        // Without good globals: the newest save of all (count 9), the same here.
        assert_eq!(line(&read(r, &paper_mario_save(&[(0, 0, 5, 1000, 1, 3), (2, 1, 9, frames, 3, 9)], None), None).0), "3 of 7 Star Spirits · Mario Lv. 9 · game clock 12:03");
        // A file never played: the game's file menu says "First Play" and nothing else (a save the game wrote, 15.11.).
        assert_eq!(read(r, &paper_mario_save(&[(0, 0, 1, 0, 0, 1)], None), None).0, None);
        // Inside mupen64plus's .srm.
        let mut srm = vec![0xFFu8; 0x48800];
        srm[0x28800..0x48800].copy_from_slice(&save);
        assert_eq!(line(&read(r, &srm, None).0), "3 of 7 Star Spirits · Mario Lv. 9 · game clock 12:03");
        let mut broken = save.clone();
        broken[2 * 0x4000 + 0x200] ^= 1;
        broken[0x4000 + 0x200] ^= 1;
        assert_eq!(read(r, &broken, None).0, None, "file 1's saves both damaged");
    }

    /// Mario Kart 64's EEPROM with these Grand Prix points (one byte per class).
    pub(crate) fn mario_kart_64_save(points: [u8; 4]) -> Vec<u8> {
        let mut s = vec![0u8; 512];
        s[0x180..0x184].copy_from_slice(&points);
        let c1 = s[0x180..0x185].iter().enumerate().fold(0u32, |a, (i, b)| a + (*b as u32 + 1) * (i as u32 + 1) + i as u32) as u8;
        s[0x186] = c1;
        s[0x187] = c1.wrapping_add(90);
        s
    }

    #[test]
    fn mario_kart_64_counts_gold_cups() {
        let r = release_of(MarioKart64, En);
        // 50cc: all four gold; 100cc: gold, silver, bronze, none; 150cc: one gold.
        let save = mario_kart_64_save([0xFF, 0b00_01_10_11, 0b11, 0]);
        assert_eq!(line(&read(r, &save, None).0), "6 of 16 gold cups");
        let mut broken = save.clone();
        broken[0x181] ^= 0x40;
        assert_eq!(read(r, &broken, None).0, None, "points that don't match the check bytes");
    }

    /// Star Fox 64's EEPROM: planet flags as given, both copies signed.
    pub(crate) fn star_fox_64_save(planets: &[u8]) -> Vec<u8> {
        let mut s = vec![0u8; 512];
        for at in [0, 0x100] {
            let d = &mut s[at..at + 0x100];
            d[..planets.len()].copy_from_slice(planets);
            d[0x14] = 1;
            d[0x15..0x18].copy_from_slice(&[99, 99, 99]);
            let mut c: u16 = 0;
            for &b in &d[..0xFE] {
                c ^= b as u16;
                c <<= 1;
                c = (c & 0xFE) | ((c >> 8) & 1);
            }
            d[0xFE..0x100].copy_from_slice(&((c & 0xFF) | 0x9500).to_be_bytes());
        }
        s
    }

    #[test]
    fn star_fox_64_counts_medals() {
        let r = release_of(StarFox64, En);
        // Corneria: played, cleared, medal; Meteo: played, cleared; Katina: medal and Expert medal.
        let save = star_fox_64_save(&[0x07, 0x05, 0x1F]);
        assert_eq!(line(&read(r, &save, None).0), "2 medals · 1 in Expert");
        assert_eq!(line(&read(r, &star_fox_64_save(&[0x07]), None).0), "1 medal");
        assert_eq!(read(r, &star_fox_64_save(&[0x02]), None).0, None, "a medal without its clear: the bits are not what we think");
        let mut broken = save.clone();
        broken[1] ^= 1;
        broken[0x101] ^= 1;
        assert_eq!(read(r, &broken, None).0, None);
    }

    /// Diddy Kong Racing's EEPROM: file `i` with `total` golden balloons (and a world's few), signed as the game does.
    pub(crate) fn dkr_save(i: usize, total: u8) -> Vec<u8> {
        let mut s = vec![0u8; 512];
        let f = &mut s[i * 40..(i + 1) * 40];
        let mut put = |from: usize, n: usize, v: u32| {
            for k in 0..n {
                let b = from + k;
                if v >> (n - 1 - k) & 1 != 0 {
                    f[b / 8] |= 1 << (7 - b % 8);
                }
            }
        };
        put(16, 2, 2); // a course cleared
        put(112, 7, total as u32);
        put(119, 7, total.min(4) as u32);
        let sum = f[2..].iter().fold(5u16, |a, b| a.wrapping_add(*b as u16));
        f[..2].copy_from_slice(&sum.to_be_bytes());
        s
    }

    #[test]
    fn diddy_kong_racing_counts_golden_balloons() {
        let r = release_of(DiddyKongRacing, En);
        assert_eq!(line(&read(r, &dkr_save(2, 34), None).0), "34 of 47 golden balloons");
        let mut broken = dkr_save(0, 10);
        broken[20] ^= 1;
        assert_eq!(read(r, &broken, None).0, None);
        assert_eq!(read(r, &dkr_save(0, 60), None).0, None, "60 balloons don't exist");
    }

    /// Final Fantasy III's 8 KiB with one slot: `slot` (0-2) holds `leader` (name, level) leading the active party.
    pub(crate) fn ff6_save(slot: usize, leader: (&str, u8), (h, m): (u8, u8)) -> Vec<u8> {
        let mut s = vec![0x60u8; 0x2000];
        let f = &mut s[slot * 0xA00..(slot + 1) * 0xA00];
        f.fill(0);
        let name: Vec<u8> = leader.0.bytes().map(|c| if c.is_ascii_uppercase() { c - b'A' + 0x80 } else { c - b'a' + 0x9A }).chain(std::iter::repeat(0xFF)).take(6).collect();
        // Character 3 leads party 1 (first row); character 0 is in it too, second row, and marked 0x80 as the game
        // leaves it after a change of order (it shows the first row).
        f[3 * 0x25 + 2..3 * 0x25 + 8].copy_from_slice(&name);
        f[3 * 0x25 + 8] = leader.1;
        f[0x250] = 0x80 | 0x40 | 1 << 3 | 1;
        f[0x253] = 0x40 | 1;
        f[0x46D] = 1;
        f[0x263] = h;
        f[0x264] = m;
        let sum = f[..0x9FE].iter().fold(0u16, |a, b| a.wrapping_add(*b as u16));
        f[0x9FE..0xA00].copy_from_slice(&sum.to_le_bytes());
        s[0x1FF0] = slot as u8 + 1;
        s
    }

    /// EarthBound's 8 KiB: file `i` (both blocks) with `party` (character numbers) and the leader's name and level.
    pub(crate) fn earthbound_save(i: usize, party: &[u8], name: &str, level: u8) -> Vec<u8> {
        let mut s = vec![0u8; 0x2000];
        // As the game writes it from its first start: the header in all six blocks, the empty files' sums 0.
        for k in 0..6 {
            s[k * 1280..k * 1280 + 20].copy_from_slice(b"HAL Laboratory, inc.");
        }
        for k in [2 * i, 2 * i + 1] {
            let b = &mut s[k * 1280..(k + 1) * 1280];
            b[32 + 122..32 + 122 + party.len()].copy_from_slice(party);
            let ch = 505 + (party[0] as usize - 1) * 95;
            for (j, c) in name.bytes().enumerate() {
                b[ch + j] = if c.is_ascii_uppercase() { c - b'A' + 0x71 } else { c - b'a' + 0x91 };
            }
            b[ch + 5] = level;
            let sum = b[32..].iter().fold(0u16, |a, x| a.wrapping_add(*x as u16));
            let xor = (32..1280).step_by(2).fold(0u16, |a, w| a ^ u16::from_le_bytes([b[w], b[w + 1]]));
            b[28..30].copy_from_slice(&sum.to_le_bytes());
            b[30..32].copy_from_slice(&xor.to_le_bytes());
        }
        s
    }

    #[test]
    fn earthbound_names_the_leader_and_the_friends() {
        let r = release_of(EarthBound, En);
        assert_eq!(line(&read(r, &earthbound_save(1, &[1, 2, 3, 0, 0, 0], "Ness", 23), None).0), "Ness Lv. 23 · 2 friends");
        assert_eq!(line(&read(r, &earthbound_save(0, &[1, 0, 0, 0, 0, 0], "Lucas", 4), None).0), "Lucas Lv. 4");
        let mut broken = earthbound_save(2, &[1, 2, 0, 0, 0, 0], "Ness", 9);
        broken[4 * 1280 + 600] ^= 1;
        assert_eq!(line(&read(r, &broken, None).0), "Ness Lv. 9 · 1 friend", "the copy");
        broken[5 * 1280 + 600] ^= 1;
        assert_eq!(read(r, &broken, None).0, None);
    }

    #[test]
    fn final_fantasy_6_names_the_party_leader() {
        let r = release_of(FinalFantasy6, En);
        assert_eq!(line(&read(r, &ff6_save(1, ("TERRA", 32), (18, 44)), None).0), "Terra Lv. 32 · game clock 18:44");
        // A name the player gave keeps its spelling.
        assert_eq!(line(&read(r, &ff6_save(0, ("Tina", 5), (0, 50)), None).0), "Tina Lv. 5 · game clock 0:50");
        // A real never-saved SRAM (all 0x60): nothing.
        assert_eq!(read(r, &vec![0x60u8; 0x2000], None).0, None);
        let mut broken = ff6_save(2, ("CELES", 40), (30, 0));
        broken[2 * 0xA00 + 0x100] ^= 1;
        assert_eq!(read(r, &broken, None).0, None);
    }

    /// Link's Awakening DX's 8 KiB with `files` (file, instruments bits, hearts), as the game writes it: 1, 3, 5, 7, 9 in
    /// all three places from its first start on, a name only in the files played.
    pub(crate) fn ladx_save(files: &[(usize, u8, u8)]) -> Vec<u8> {
        let mut s = vec![0u8; 0x2000];
        for i in 0..3 {
            s[0x100 + i * 0x3AD..0x100 + i * 0x3AD + 5].copy_from_slice(&[1, 3, 5, 7, 9]);
        }
        for &(i, inst, hearts) in files {
            let f = &mut s[0x100 + i * 0x3AD..0x100 + (i + 1) * 0x3AD];
            f[5 + 0xDB4F - 0xD800..5 + 0xDB54 - 0xD800].copy_from_slice(&[0x42; 5]);
            f[5 + 0xDB5B - 0xD800] = hearts;
            for k in 0..8 {
                if inst & (1 << k) != 0 {
                    f[5 + 0xDB65 - 0xD800 + k] = 0x02;
                }
            }
        }
        s
    }

    /// The Minish Cap's 8 KiB EEPROM with `files` (file, elements bits as 2-bit values, most health), the header
    /// choosing `chosen`; `reversed`: each 8-byte block stored back to front, as some emulators keep it.
    pub(crate) fn minish_save(files: &[(usize, u8, u8)], chosen: Option<u8>, reversed: bool) -> Vec<u8> {
        let mut e = vec![0xFFu8; 0x2000];
        let sum = |b: &[u8]| (0..b.len() / 2).fold(0u32, |a, w| a.wrapping_add((u16le(b, 2 * w) ^ (b.len() - 2 * w) as u16) as u32)) as u16;
        let put = |e: &mut Vec<u8>, status: usize, data: usize, d: &[u8]| {
            for c in [0, 0x1000] {
                e[data + c..data + c + d.len()].copy_from_slice(d);
                let total = sum(b"3ZCM").wrapping_add(sum(d));
                e[status + c..status + c + 2].copy_from_slice(&total.to_le_bytes());
                e[status + c + 2..status + c + 4].copy_from_slice(&total.wrapping_neg().to_le_bytes());
                e[status + c + 4..status + c + 8].copy_from_slice(b"3ZCM");
            }
        };
        for &(i, elements, max) in files {
            let mut f = vec![0u8; 0x500];
            f[1] = 1;
            f[0x80..0x86].copy_from_slice(b"LINK\0\0");
            f[0x80 + 5] = i as u8;
            f[0xA8 + 3] = max;
            f[0xF2 + 0x10] = elements;
            put(&mut e, 0x30 + 0x10 * i, 0x80 + 0x500 * i, &f);
        }
        if let Some(c) = chosen {
            let mut h = vec![0u8; 0x10];
            h[..4].copy_from_slice(b"AGBZ");
            h[4] = c;
            put(&mut e, 0x20, 0x70, &h);
        }
        if reversed {
            e = e.chunks(8).flat_map(|b| b.iter().rev().copied()).collect();
        }
        e
    }

    /// Majora's Mask's 128 KiB flash with `files` (file, remains bits, most health, as an owl save), each written to its
    /// place and backup; `flipped`: 32-bit words the other way round.
    pub(crate) fn majora_save(files: &[(usize, u8, i16, bool)], flipped: bool) -> Vec<u8> {
        let mut s = vec![0xFFu8; 0x20000];
        for &(i, remains, max, owl) in files {
            let size = if owl { 0x3CA0 } else { 0x100C };
            let mut f = vec![0u8; size];
            f[0x24..0x2A].copy_from_slice(b"ZELDA3");
            f[0x2C] = b'L' + i as u8;
            f[0x23] = owl as u8;
            f[0x34..0x36].copy_from_slice(&max.to_be_bytes());
            f[0xBF] = remains;
            let sum = f.iter().fold(0u16, |a, b| a.wrapping_add(*b as u16));
            f[0x100A..0x100C].copy_from_slice(&sum.to_be_bytes());
            let at = if owl { 0x8000 + 0x8000 * i } else { 0x4000 * i };
            for at in [at, at + if owl { 0x4000 } else { 0x2000 }] {
                s[at..at + size].copy_from_slice(&f);
            }
        }
        if flipped {
            s = s.chunks(4).flat_map(|w| w.iter().rev().copied()).collect();
        }
        s
    }

    #[test]
    fn majoras_mask_counts_remains_and_hearts_owl_save_first() {
        let r = release_of(MajorasMask, En);
        assert_eq!(line(&read(r, &majora_save(&[(0, 0b0011, 0x90, false)], false), None).0), "2 of 4 remains · 9 hearts");
        let both = majora_save(&[(1, 0b0001, 0x50, false), (1, 0b0111, 0xC0, true)], true);
        assert_eq!(line(&read(r, &both, None).0), "3 of 4 remains · 12 hearts", "the owl save, words flipped");
        let mut srm = vec![0u8; 0x48800];
        srm[0x28800..].copy_from_slice(&majora_save(&[(0, 0b1111, 0x140, false)], false));
        assert_eq!(line(&read(r, &srm, None).0), "4 of 4 remains · 20 hearts", "inside mupen64plus's file");
        let mut bad = majora_save(&[(0, 0b0011, 0x90, false)], false);
        bad[0xBF] = 0;
        bad[0x20BF] = 0;
        assert_eq!(read(r, &bad, None).0, None, "the sum no longer adds up");
        assert_eq!(read(r, &majora_save(&[(0, 0, 0x55, false)], false), None).0, None, "health isn't whole hearts");
    }

    /// An Oracle game's 8 KiB with `files` (file, essences bits, most health), each written to both places.
    pub(crate) fn oracle_save(ages: bool, files: &[(usize, u8, u8)]) -> Vec<u8> {
        let mut s = vec![0u8; 0x2000];
        for &(i, essences, max) in files {
            let mut f = vec![0u8; 0x550];
            f[2..10].copy_from_slice(if ages { b"Z21216-0" } else { b"Z11216-0" });
            f[0x52 + i] = b'A';
            let (at_max, at_ess) = if ages { (0xFB, 0x10F) } else { (0xF3, 0x10B) };
            f[at_max] = max;
            f[at_ess] = essences;
            let sum = (1..0x550 / 2).fold(0u16, |a, w| a.wrapping_add(u16le(&f, 2 * w)));
            f[..2].copy_from_slice(&sum.to_le_bytes());
            for at in [[0x10, 0x560, 0xAB0][i], [0x1000, 0x1550, 0x1AA0][i]] {
                s[at..at + 0x550].copy_from_slice(&f);
            }
        }
        s
    }

    #[test]
    fn the_oracles_count_essences_and_hearts() {
        let ages = release_of(OracleOfAges, En);
        let seasons = release_of(OracleOfSeasons, En);
        assert_eq!(line(&read(ages, &oracle_save(true, &[(1, 0b0001_1111, 36)]), None).0), "5 of 8 essences · 9 hearts");
        assert_eq!(line(&read(seasons, &oracle_save(false, &[(0, 0b11, 16)]), None).0), "2 of 8 essences · 4 hearts");
        assert_eq!(read(ages, &oracle_save(false, &[(0, 0b11, 16)]), None).0, None, "a Seasons save isn't Ages'");
        let mut damaged = oracle_save(true, &[(2, 0b1, 12)]);
        damaged[0xAB0 + 0x20] ^= 1;
        assert_eq!(line(&read(ages, &damaged, None).0), "1 of 8 essences · 3 hearts", "the copy");
        damaged[0x1AA0 + 0x20] ^= 1;
        assert_eq!(read(ages, &damaged, None).0, None, "both copies damaged");
        assert_eq!(read(ages, &oracle_save(true, &[(0, 0, 13)]), None).0, None, "health isn't whole hearts");
    }

    #[test]
    fn minish_cap_counts_elements_and_hearts_in_the_file_chosen_last() {
        let r = release_of(MinishCap, En);
        let two = minish_save(&[(0, 0b0101, 48), (2, 0b0101_0101, 120)], Some(2), false);
        assert_eq!(line(&read(r, &two, None).0), "4 of 4 elements · 15 hearts");
        let two = minish_save(&[(0, 0b0101, 48), (2, 0b0101_0101, 120)], Some(0), true);
        assert_eq!(line(&read(r, &two, None).0), "2 of 4 elements · 6 hearts", "an emulator that keeps the blocks reversed");
        let one = minish_save(&[(1, 0, 24)], None, false);
        assert_eq!(line(&read(r, &one, None).0), "0 of 4 elements · 3 hearts");
    }

    #[test]
    fn minish_cap_says_nothing_for_a_damaged_or_odd_file() {
        let r = release_of(MinishCap, En);
        let mut bad = minish_save(&[(0, 0b01, 48)], Some(0), false);
        bad[0x80 + 0xA8 + 3] = 56;
        bad[0x1080 + 0xA8 + 3] = 56;
        assert_eq!(read(r, &bad, None).0, None, "the sum no longer adds up in either copy");
        let mut first = minish_save(&[(0, 0b01, 48)], Some(0), false);
        first[0x80 + 0xA8 + 3] = 56;
        assert_eq!(line(&read(r, &first, None).0), "1 of 4 elements · 6 hearts", "the copy when the first is damaged");
        assert_eq!(read(r, &minish_save(&[(0, 0b01, 50)], Some(0), false), None).0, None, "health isn't whole hearts");
        assert_eq!(read(r, &vec![0xFF; 0x2000], None).0, None, "a fresh EEPROM");
    }

    #[test]
    fn only_releases_checked_against_the_games_show_a_line() {
        let shown = |name: &str| RELEASES.iter().find(|r| r.name == name).unwrap_or_else(|| panic!("{name}")).verified();
        // Checked: a save the game itself wrote, read as the game shows it (CASE-KNOWS-VERIFY.md, 15.11.).
        for name in [
            "Pokemon - Emerald Version (USA, Europe)",
            "Super Metroid (Japan, USA) (En,Ja)",
            "Super Mario All-Stars + Super Mario World (USA)",
            "Legend of Zelda, The - A Link to the Past (USA)",
            "Donkey Kong Country (USA) (Rev 1)",
            "Pokemon - Yellow Version - Special Pikachu Edition (USA, Europe) (CGB+SGB Enhanced)",
            // One by one, by their keys.
            "Sonic Advance (USA) (En,Ja)",
            "Sonic Advance 2 (USA) (En,Ja,Fr,De,Es,It)",
            "Wario Land 4 (USA, Europe)",
            "Kingdom Hearts - Chain of Memories (USA)",
            "Castlevania - Circle of the Moon (USA)",
            "Pokemon Pinball - Ruby & Sapphire (USA)",
        ] {
            assert!(shown(name), "{name}");
        }
        // Not checked: no ROM, another region, or no save the game could be made to write yet.
        for name in [
            "Pokemon - Smaragd-Edition (Germany)",
            "Super Metroid (Europe) (En,Fr,De)",
            "Legend of Zelda, The - A Link to the Past (Canada) (Fr)",
            // "USA" in the name unlocks none of the layouts added since: each release by its key.
            "Pokemon Mystery Dungeon - Explorers of Sky (USA)",
            "Pokemon Mystery Dungeon - Blue Rescue Team (USA, Australia)",
            "Sonic Rush (USA) (En,Ja,Fr,De,Es,It)",
            "Sonic Advance 3 (USA) (En,Ja,Fr,De,Es,It)",
            "Pokemon Mystery Dungeon - Explorers of Sky (Europe) (En,Fr,De,Es,It)",
            "Sonic Rush (Europe) (En,Ja,Fr,De,Es,It)",
            "Sonic Advance (Europe) (En,Ja,Fr,De,Es)",
            "Sonic Advance 2 (Europe) (En,Ja,Fr,De,Es,It)",
            "Sonic Advance 3 (Europe) (En,Ja,Fr,De,Es,It)",
            "Kingdom Hearts - Chain of Memories (Europe) (En,Fr,De,Es,It)",
            "Castlevania (Europe)",
            "Crash Bandicoot (USA)",
            "Crash Bandicoot (Europe)",
            "CTR - Crash Team Racing (USA)",
            "CTR - Crash Team Racing (Europe)",
            "Silent Hill (USA)",
            "Silent Hill (Europe)",
            "Chrono Cross (USA)",
            "Tomb Raider II (USA)",
            "Tomb Raider II (Europe)",
        ] {
            assert!(!shown(name), "{name}");
        }
        for r in RELEASES.iter().filter(|r| r.kind as u32 >= BanjoTooie as u32) {
            assert!(!r.verified(), "{}: no save this release wrote was compared yet", r.name);
        }
        assert!(shown("Pokemon - Platinum Version (USA) / (Europe)") && !shown("Pokemon - Platin-Edition (Germany)"));
        assert!(shown("Diddy Kong Racing (Europe) (En,Fr,De) (Rev 1)") && !shown("Diddy Kong Racing (Japan)"));
    }

    /// Game codes, disc keys and checksums share one key space: a key twice would unlock or read the wrong game.
    #[test]
    fn every_release_has_a_key_of_its_own() {
        let mut seen = std::collections::HashMap::new();
        for r in RELEASES {
            if let Some(other) = seen.insert(r.crc, r.name) {
                panic!("{:08X} is both {other} and {}", r.crc, r.name);
            }
        }
        for key in CHECKED_KEYS {
            assert!(seen.contains_key(key), "{key:08X} unlocks a release that is not in the table");
        }
    }

    /// The ten discs of the five newest PlayStation games: nine keys, Chrono Cross' two discs one game.
    #[test]
    fn the_newest_discs_are_known_by_their_serials() {
        for (serial, key, kind) in [
            ("SCUS-94900", b"CB1U", CrashBandicoot),
            ("SCES-00344", b"CB1E", CrashBandicoot),
            ("SCUS-94426", b"CTRU", CrashTeamRacing),
            ("SCES-02105", b"CTRE", CrashTeamRacing),
            ("SLUS-00707", b"SH1U", SilentHill),
            ("SLES-01514", b"SH1E", SilentHill),
            ("SLUS-01041", b"CCRU", ChronoCross),
            ("SLUS-01080", b"CCRU", ChronoCross),
            ("SLUS-00437", b"TR2U", TombRaider2),
            ("SLES-00718", b"TR2E", TombRaider2),
        ] {
            let found = ps1_key(serial).unwrap_or_else(|| panic!("{serial}"));
            assert_eq!(found, u32::from_be_bytes(*key), "{serial}");
            assert_eq!(release(found, None).map(|r| r.kind), Some(kind), "{serial}");
        }
        // Japan's discs keep another card.
        assert_eq!(ps1_key("SCPS-10031"), None);
    }

    #[test]
    fn the_two_crcs_differ_only_in_their_start() {
        // The catalogued check values of CRC-16/XMODEM and CRC-16/CCITT-FALSE.
        assert_eq!((crc16_xmodem(b"123456789"), crc16_ccitt(b"123456789")), (0x31C3, 0x29B1));
    }

    /// One release unlocked is another signature, so "no line" kept in the cache is asked again after an update.
    #[test]
    fn unlocking_one_release_changes_the_signature() {
        assert_eq!(signature_with(Release::verified), releases_signature());
        for changed in RELEASES {
            assert_ne!(signature_with(|r| r.verified() != (r.crc == changed.crc)), releases_signature(), "{}", changed.name);
        }
    }

    #[test]
    fn a_tally_says_its_facts_in_order_with_one_clock() {
        let p = Progress::Tally {
            parts: [Some(Part::Lead("Nathan".into(), 57)), None, Some(Part::MapTenths(509))],
            meter: None,
            clock: Some((23, 5)),
        };
        assert_eq!(p.parts(), ["Nathan Lv. 57", "50.9% map", "game clock 23:05"]);
        assert_eq!((p.clock(), p.meter()), (Some((23, 5)), None));
        let of = |done, of| Progress::Tally { parts: [Some(Part::Of(Goal::Cds, done, of)), None, None], meter: Some((done, of)), clock: None };
        assert_eq!(of(3, 8).meter(), Some(Meter::Marks { done: 3, of: 8 }), "few enough for a mark each");
        assert_eq!(of(3, 9).meter(), Some(Meter::Share { done: 3, of: 9 }));
        assert_eq!(of(300, 1000).meter(), Some(Meter::Share { done: 300, of: 1000 }));
        assert_eq!(of(3, 8).clock(), None);
        // No clock kept is never told as 0:00.
        assert_eq!(Progress::Survival { scenario: "Leon A", area: "Lobby", saves: 1, hours: 0, minutes: 0 }.clock(), None);
    }

    #[test]
    fn links_awakening_counts_instruments_and_hearts() {
        let r = release_of(LinksAwakening, En);
        // The game marks all three places on its first start (seen in a save the game itself wrote, 15.11.): the one
        // named file is the one played, with nothing remembered yet.
        assert_eq!(line(&read(r, &ladx_save(&[(1, 0b0001_1111, 9)]), None).0), "5 of 8 instruments · 9 hearts");
        assert_eq!(read(r, &ladx_save(&[]), None).0, None, "places marked, no file named");
        assert_eq!(read(r, &ladx_save(&[(0, 1, 30)]), None).0, None, "30 heart containers don't exist");
        assert_eq!(read(r, &vec![0u8; 0x2000], None).0, None, "no file there");
    }

    /// Super Mario World's 2 KiB with `exits` for each file that is there (None: never saved).
    /// Letters of a DS game: generation 4's table or generation 5's UTF-16, ended with 0xFFFF, in `len` bytes.
    fn ds_text(s: &str, gen5: bool, len: usize) -> Vec<u8> {
        let mut out: Vec<u8> = s
            .chars()
            .flat_map(|c| {
                let v: u16 = if gen5 {
                    c as u16
                } else {
                    match c {
                        '0'..='9' => 0x0121 + (c as u16 - '0' as u16),
                        'A'..='Z' => 0x012B + (c as u16 - 'A' as u16),
                        'a'..='z' => 0x0145 + (c as u16 - 'a' as u16),
                        'À'..='ÿ' => 0x015F + (c as u16 - 0xC0),
                        '.' => 0x01AE,
                        '-' => 0x01BE,
                        ' ' => 0x01DE,
                        'ア' => 0x0052, // a katakana letter
                        _ => panic!("{c}"),
                    }
                };
                v.to_le_bytes()
            })
            .collect();
        out.extend([0xFF, 0xFF]);
        out.resize(len, 0xFF);
        out
    }

    /// A DS party Pokémon (236 bytes in generation 4, 220 in 5), scrambled as the game keeps it, with its checksum.
    pub(crate) fn ds_mon_bytes(pid: u32, species: u16, name: &str, level: u8, egg: bool, gen5: bool) -> Vec<u8> {
        let mut parts = [[0u8; 32]; 4];
        parts[0][..2].copy_from_slice(&species.to_le_bytes());
        let iv: u32 = 0x1234_5678 & !(3 << 30) | if egg { 1 << 30 } else { 0 };
        parts[1][0x10..0x14].copy_from_slice(&iv.to_le_bytes());
        parts[2][..22].copy_from_slice(&ds_text(name, gen5, 22));
        let plain: Vec<u8> = parts.concat();
        let sum = (0..64).fold(0u16, |a, i| a.wrapping_add(u16le(&plain, i * 2)));
        let order = DS_ORDER[(((pid >> 13) & 31) % 24) as usize];
        let mut stored = vec![0u8; 128];
        for (i, part) in parts.iter().enumerate() {
            stored[order[i] as usize * 32..order[i] as usize * 32 + 32].copy_from_slice(part);
        }
        let mut m = vec![0u8; if gen5 { 220 } else { 236 }];
        m[..4].copy_from_slice(&pid.to_le_bytes());
        m[6..8].copy_from_slice(&sum.to_le_bytes());
        m[8..136].copy_from_slice(&ds_crypt(&stored, sum as u32));
        let mut stats = vec![0u8; m.len() - 136];
        stats[4] = level;
        m[136..].copy_from_slice(&ds_crypt(&stats, pid));
        m
    }

    /// A DS team for the saves below: (name, level, egg), species 387 on (Turtwig …), an egg Pokémon 175.
    fn ds_party(team: &[(&str, u8, bool)], gen5: bool) -> Vec<u8> {
        team.iter()
            .enumerate()
            .flat_map(|(i, (name, level, egg))| {
                let pid = 0x9E37_79B9u32.wrapping_mul(i as u32 + 3);
                ds_mon_bytes(pid, if *egg { 175 } else { 387 + i as u16 }, name, *level, *egg, gen5)
            })
            .collect()
    }

    /// A Diamond/Pearl, Platinum or HeartGold/SoulSilver save of 512 KiB: the general block in both halves, the first
    /// with counters (`first`), the second with (`second`) and its own team and clock; a `None` half stays blank flash.
    pub(crate) fn gen4_save(kind: Kind, halves: [Option<((u32, u32), &[(&str, u8, bool)], (u8, u8), (u16, u8))>; 2]) -> Vec<u8> {
        let (size, covered, trainer, party) = match kind {
            DiamondPearl => (0xC100, 0xC100 - 0x14, 0x64, 0x98),
            Platinum => (0xCF2C, 0xCF2C - 0x14, 0x68, 0xA0),
            _ => (0xF628, 0xF628 - 0x10, 0x64, 0x98),
        };
        let mut s = vec![0xFFu8; 0x80000];
        for (half, h) in halves.iter().enumerate() {
            let Some(((save_no, block_no), team, (johto, kanto), (hours, minutes))) = h else { continue };
            let mut g = vec![0u8; size];
            g[trainer..trainer + 16].copy_from_slice(&ds_text("LUCAS", false, 16));
            g[trainer + 0x1A] = *johto;
            g[trainer + 0x1F] = *kanto;
            g[trainer + 0x22..trainer + 0x24].copy_from_slice(&hours.to_le_bytes());
            g[trainer + 0x24] = *minutes;
            g[trainer + 0x25] = 7;
            g[party - 4] = team.len() as u8;
            let p = ds_party(team, false);
            g[party..party + p.len()].copy_from_slice(&p);
            let foot = size - 0x14;
            g[foot..foot + 4].copy_from_slice(&save_no.to_le_bytes());
            g[foot + 4..foot + 8].copy_from_slice(&block_no.to_le_bytes());
            g[foot + 8..foot + 12].copy_from_slice(&(size as u32).to_le_bytes());
            g[foot + 12..foot + 16].copy_from_slice(&0x2006_0623u32.to_le_bytes());
            let sum = crc16_ccitt(&g[..covered]);
            g[size - 2..].copy_from_slice(&sum.to_le_bytes());
            s[half * 0x40000..half * 0x40000 + size].copy_from_slice(&g);
        }
        s
    }

    /// A Black/White or Black 2/White 2 save of 512 KiB: the party, the trainer's clock and the badges, each block with
    /// its CRC after it and in the table of sums.
    pub(crate) fn gen5_save(kind: Kind, team: &[(&str, u8, bool)], badges: u8, (hours, minutes): (u16, u8)) -> Vec<u8> {
        let (trainer_len, misc, misc_len, sums) = if kind == BlackWhite { (0x68, 0x21200, 0xEC, 0x23F00) } else { (0xB0, 0x21100, 0xF0, 0x25F00) };
        let mut s = vec![0u8; 0x80000];
        s[0x18E00 + 4] = team.len() as u8;
        let p = ds_party(team, true);
        s[0x18E08..0x18E08 + p.len()].copy_from_slice(&p);
        s[0x19404..0x19404 + 16].copy_from_slice(&ds_text("Hilda", true, 16));
        s[0x19424..0x19426].copy_from_slice(&hours.to_le_bytes());
        s[0x19426] = minutes;
        s[misc + 4] = badges;
        for (at, len, index) in [(0x18E00, 0x534, 26), (0x19400, trainer_len, 27), (misc, misc_len, 52)] {
            let sum = crc16_ccitt(&s[at..at + len]).to_le_bytes();
            s[at + len + 2..at + len + 4].copy_from_slice(&sum);
            s[sums + 2 * index..sums + 2 * index + 2].copy_from_slice(&sum);
        }
        s
    }

    /// The CRC the DS games use: CCITT from 0xFFFF, no final XOR ("123456789" gives 0x29B1, the standard check value).
    #[test]
    fn the_ds_crc_is_ccitt_from_ffff() {
        assert_eq!(crc16_ccitt(b"123456789"), 0x29B1);
        assert_eq!(crc16_ccitt(b""), 0xFFFF);
    }

    #[test]
    fn the_ds_games_say_badges_the_first_pokemon_and_the_clock() {
        let team: &[(&str, u8, bool)] = &[("TURTWIG", 14, false)];
        let save = gen4_save(DiamondPearl, [Some(((3, 1), team, (0b11, 0), (4, 5))), None]);
        assert_eq!(line(&read(release_of(DiamondPearl, En), &save, None).0), "2 badges · Turtwig Lv. 14 · game clock 4:05");
        let team: &[(&str, u8, bool)] = &[("EGG", 1, true), ("PLINFA", 31, false)];
        let save = gen4_save(Platinum, [None, Some(((9, 2), team, (0xFF, 0), (120, 59)))]);
        assert_eq!(line(&read(release_of(Platinum, De), &save, None).0), "8 badges · Plinfa Lv. 31 · game clock 120:59");
        // HeartGold and SoulSilver count Kanto's badges too.
        let team: &[(&str, u8, bool)] = &[("Blaze", 50, false)];
        let save = gen4_save(HeartGoldSoulSilver, [Some(((40, 3), team, (0xFF, 0b111), (55, 0))), None]);
        assert_eq!(line(&read(release_of(HeartGoldSoulSilver, En), &save, None).0), "11 badges · Blaze Lv. 50 · game clock 55:00");
        let save = gen5_save(BlackWhite, &[("Tepig", 9, false)], 1, (2, 30));
        assert_eq!(line(&read(release_of(BlackWhite, Fr), &save, None).0), "1 badge · Tepig Lv. 9 · game clock 2:30");
        let save = gen5_save(BlackWhite2, &[("Oshawott", 22, false), ("Éclair", 20, false)], 0b1111, (10, 1));
        assert_eq!(line(&read(release_of(BlackWhite2, It), &save, None).0), "4 badges · Oshawott Lv. 22 · game clock 10:01");
        // Black's blocks are not Black 2's.
        assert_eq!(read(release_of(BlackWhite, En), &save, None).0, None);
    }

    /// The general block is saved in turns to its two places; the newer one counts, by the save counter, then the
    /// block's own; a damaged newer one (a save cut short) leaves the older one, as the game loads it.
    #[test]
    fn the_ds_games_read_the_newer_valid_block() {
        let old: &[(&str, u8, bool)] = &[("CHIMCHAR", 10, false)];
        let new: &[(&str, u8, bool)] = &[("MONFERNO", 18, false)];
        let r = release_of(Platinum, En);
        let save = gen4_save(Platinum, [Some(((5, 1), old, (1, 0), (3, 0))), Some(((6, 1), new, (0b11, 0), (5, 0)))]);
        assert_eq!(line(&read(r, &save, None).0), "2 badges · Monferno Lv. 18 · game clock 5:00");
        let save = gen4_save(Platinum, [Some(((7, 1), old, (1, 0), (3, 0))), Some(((6, 9), new, (0b11, 0), (5, 0)))]);
        assert_eq!(line(&read(r, &save, None).0), "1 badge · Chimchar Lv. 10 · game clock 3:00", "the save counter first");
        let save = gen4_save(Platinum, [Some(((6, 2), old, (1, 0), (3, 0))), Some(((6, 1), new, (0b11, 0), (5, 0)))]);
        assert_eq!(line(&read(r, &save, None).0), "1 badge · Chimchar Lv. 10 · game clock 3:00", "then the block's");
        let mut cut = gen4_save(Platinum, [Some(((5, 1), old, (1, 0), (3, 0))), Some(((6, 1), new, (0b11, 0), (5, 0)))]);
        cut[0x40000 + 0x200] ^= 0x10;
        assert_eq!(line(&read(r, &cut, None).0), "1 badge · Chimchar Lv. 10 · game clock 3:00", "a damaged newer copy");
        // A fresh flash's counters (0xFFFFFFFF) are the oldest.
        let save = gen4_save(Platinum, [Some(((u32::MAX, u32::MAX), old, (1, 0), (3, 0))), Some(((0, 0), new, (0b11, 0), (5, 0)))]);
        assert_eq!(line(&read(r, &save, None).0), "2 badges · Monferno Lv. 18 · game clock 5:00");
    }

    /// Melon DS writes the bare 512 KiB, DeSmuME (`.dsv`) adds its footer after them; both read the same.
    #[test]
    fn a_desmume_footer_after_the_save_changes_nothing() {
        let team: &[(&str, u8, bool)] = &[("PIPLUP", 7, false)];
        let mut save = gen4_save(DiamondPearl, [Some(((1, 1), team, (0, 0), (0, 40))), None]);
        save.extend_from_slice(b"|<--Snip above here to create a raw sav by excluding this DeSmuME savedata footer:");
        save.extend_from_slice(&[0u8; 40]);
        save.extend_from_slice(b"|-DESMUME SAVE-|");
        assert_eq!(line(&read(release_of(DiamondPearl, Es), &save, None).0), "No badges yet · Piplup Lv. 7 · game clock 0:40");
    }

    /// Damaged, blank, short or foreign saves show nothing; a Pokémon that fails its own checksum leaves out the team
    /// row (and the name, when it might be the lead), never the line.
    #[test]
    fn a_ds_save_that_isnt_sure_shows_nothing_or_less() {
        for kind in [DiamondPearl, Platinum, HeartGoldSoulSilver, BlackWhite, BlackWhite2] {
            let r = release_of(kind, En);
            for blank in [vec![0u8; 0x80000], vec![0xFFu8; 0x80000], vec![0u8; 0x1000], Vec::new()] {
                assert_eq!(read(r, &blank, None).0, None, "{kind:?}: an empty or short file");
            }
        }
        let team: &[(&str, u8, bool)] = &[("TURTWIG", 14, false)];
        let pearl = gen4_save(DiamondPearl, [Some(((1, 1), team, (1, 0), (1, 0))), None]);
        assert_eq!(read(release_of(Platinum, En), &pearl, None).0, None, "Pearl's block is not Platinum's");
        assert_eq!(read(release_of(HeartGoldSoulSilver, En), &pearl, None).0, None);
        let mut broken = gen4_save(HeartGoldSoulSilver, [Some(((1, 1), &[("CYNDAQUIL", 5, false), ("SENTRET", 3, false)], (1, 0), (1, 0))), None]);
        broken[0x98 + 236 + 0x40] ^= 1;
        let sum = crc16_ccitt(&broken[..0xF628 - 0x10]);
        broken[0xF626..0xF628].copy_from_slice(&sum.to_le_bytes());
        let Some(Progress::Pokemon { lead, art, .. }) = read(release_of(HeartGoldSoulSilver, En), &broken, None).0 else { panic!() };
        assert_eq!((lead, art.team), (Some(("Cyndaquil".into(), 5)), vec![]), "the second Pokémon fails: no team row, the lead stays");
        broken[0x98 + 0x40] ^= 1;
        let sum = crc16_ccitt(&broken[..0xF628 - 0x10]);
        broken[0xF626..0xF628].copy_from_slice(&sum.to_le_bytes());
        assert_eq!(line(&read(release_of(HeartGoldSoulSilver, En), &broken, None).0), "1 badge · game clock 1:00", "the lead unsure: no name");
        // A level the game can't have.
        let save = gen5_save(BlackWhite, &[("Snivy", 140, false)], 1, (1, 0));
        assert_eq!(line(&read(release_of(BlackWhite, En), &save, None).0), "1 badge · game clock 1:00");
        // A Japanese trade's name is left out, not shown half.
        let save = gen4_save(DiamondPearl, [Some(((1, 1), &[("ア", 30, false)], (1, 0), (2, 0))), None]);
        assert_eq!(line(&read(release_of(DiamondPearl, En), &save, None).0), "1 badge · game clock 2:00");
    }

    #[test]
    fn the_ds_games_tell_the_pictures_the_team() {
        let save = gen4_save(HeartGoldSoulSilver, [Some(((1, 1), &[("EGG", 1, true), ("CHIKORITA", 12, false), ("PIDGEY", 4, false)], (0b101, 1), (3, 0))), None]);
        let Some(Progress::Pokemon { art, .. }) = read(release_of(HeartGoldSoulSilver, En), &save, None).0 else { panic!("no progress") };
        assert_eq!(art, TeamArt { team: vec![DS_EGG, 388, 389], badges: 0b101 });
    }

    /// DS games are known by their cartridge's game code, read from its header when the header's own sum is right;
    /// Japanese releases (another letter), other games and a broken header are not.
    #[test]
    fn a_ds_game_is_known_by_its_header() {
        let header = |code: &[u8; 4]| {
            let mut h = vec![0u8; 0x200];
            h[..10].copy_from_slice(b"POKEMON PL");
            h[0x0C..0x10].copy_from_slice(code);
            let sum = h[..0x15E].iter().fold(0xFFFFu16, |mut c, &b| {
                c ^= b as u16;
                for _ in 0..8 {
                    c = if c & 1 != 0 { (c >> 1) ^ 0xA001 } else { c >> 1 };
                }
                c
            });
            h[0x15E..0x160].copy_from_slice(&sum.to_le_bytes());
            h
        };
        let known = |h: &[u8]| ds_key(h).and_then(|k| release(k, None)).map(|r| (r.kind, r.lang));
        assert_eq!(known(&header(b"CPUE")), Some((Platinum, En)));
        assert_eq!(known(&header(b"IPGD")), Some((HeartGoldSoulSilver, De)));
        assert_eq!(known(&header(b"IRDO")), Some((BlackWhite2, En)));
        assert_eq!(known(&header(b"IPKJ")), None, "a Japanese HeartGold (and hacks made from it)");
        assert_eq!(known(&header(b"AMCE")), None, "another DS game");
        let mut bad = header(b"CPUE");
        bad[0x20] ^= 1;
        assert_eq!(known(&bad), None, "a header that fails its own sum");
        assert_eq!(known(&[0u8; 0x40]), None, "a file too short");
    }

    pub(crate) fn mario_save(exits: [Option<u8>; 3]) -> Vec<u8> {
        let mut s = vec![0u8; 0x800];
        for (i, e) in exits.iter().enumerate() {
            let Some(e) = e else { continue };
            for at in [i * 0x8F, i * 0x8F + 3 * 0x8F] {
                let f = &mut s[at..at + 0x8F];
                f[0] = 0x45 + i as u8; // a level beaten, so files differ
                f[0x8C] = *e;
                let sum = f[..0x8D].iter().fold(0u16, |a, b| a.wrapping_add(*b as u16));
                f[0x8D..0x8F].copy_from_slice(&0x5A5Au16.wrapping_sub(sum).to_le_bytes());
            }
        }
        s
    }

    /// A Link to the Past's 8 KiB: for each file that is there, (pendant bits, crystal bits, heart containers, progress).
    pub(crate) fn zelda_save(files: [Option<(u8, u8, u8, u8)>; 3]) -> Vec<u8> {
        let mut s = vec![0u8; 0x2000];
        for (i, f) in files.iter().enumerate() {
            let Some((pendants, crystals, hearts, progress)) = f else { continue };
            for at in [i * 0x500, i * 0x500 + 0xF00] {
                let f = &mut s[at..at + 0x500];
                f[0x36C] = hearts * 8;
                f[0x36D] = hearts * 8;
                f[0x374] = *pendants;
                f[0x37A] = *crystals;
                f[0x3C5] = *progress;
                f[0x3E5..0x3E7].copy_from_slice(&0x55AAu16.to_le_bytes());
                let sum = (0..0x27F).fold(0u16, |a, w| a.wrapping_add(u16le(f, w * 2)));
                f[0x4FE..0x500].copy_from_slice(&0x5A5Au16.wrapping_sub(sum).to_le_bytes());
            }
        }
        s
    }

    /// Fire Emblem's 32 KiB (`eighth`: The Sacred Stones) with `games` (save, chapter, story, state bits, clock in
    /// frames, The Sacred Stones' Normal bit) and the save written last.
    pub(crate) fn fe_save(eighth: bool, games: &[(usize, u8, u8, u8, u32, bool)], last: u8) -> Vec<u8> {
        let (head, game) = if eighth { (0x40624u32, 0x40624u32) } else { (0x30317, 0x11217) };
        let mut s = vec![0xFFu8; 0x8000];
        s[..0x64].fill(0);
        s[..7].copy_from_slice(if eighth { b"AGB-FE9" } else { b"AGB-FE7" });
        s[8..12].copy_from_slice(&head.to_le_bytes());
        s[0xC..0xE].copy_from_slice(&0x200Au16.to_le_bytes());
        let (add, xor) = (0..0x28).fold((0u32, 0u32), |(a, x), w| (a + u16le(&s, 2 * w) as u32, x ^ u16le(&s, 2 * w) as u32));
        s[0x60..0x62].copy_from_slice(&(add.wrapping_add(xor) as u16).to_le_bytes());
        s[0x62] = last;
        for &(i, chapter, story, bits, frames, normal) in games {
            let (at, size) = (0x1000 + i * 0x1800, 0x1000usize);
            let b = &mut s[at..at + size];
            b.fill(0);
            b[..4].copy_from_slice(&frames.to_le_bytes());
            b[0xC] = i as u8;
            b[0xE] = chapter;
            b[0x14] = bits;
            b[0x1B] = story;
            if normal {
                b[0x42] |= 0x20;
            }
            b[0x100 + i] = 0x5A; // the army
            let (add, xor) = (0..size / 2).fold((0u32, 0u32), |(a, x), w| (a + u16le(b, 2 * w) as u32, x ^ u16le(b, 2 * w) as u32));
            let e = &mut s[0x64 + i * 0x10..0x64 + (i + 1) * 0x10];
            e[..4].copy_from_slice(&game.to_le_bytes());
            e[4..6].copy_from_slice(&0x200Au16.to_le_bytes());
            e[6] = 0;
            e[8..10].copy_from_slice(&(at as u16).to_le_bytes());
            e[10..12].copy_from_slice(&(size as u16).to_le_bytes());
            e[12..16].copy_from_slice(&((add & 0xFFFF) | (xor << 16)).to_le_bytes());
        }
        s
    }

    const HOUR: u32 = 216_000;

    #[test]
    fn fire_emblem_says_the_chapter_the_story_the_mode_and_the_clock() {
        let r = release_of(FireEmblem7, En);
        // Hector's story counts one chapter more than Eliwood's from his chapter 15 on: index 0x16 is his 18.
        let save = fe_save(false, &[(0, 0x16, 3, 0x40, 14 * HOUR + 52 * 3600 + 59 * 60, false), (1, 0x16, 2, 0, HOUR, false)], 0);
        assert_eq!(line(&read(r, &save, None).0), "Chapter 18 · Hector · game clock 14:52");
        // The save the game wrote last, not the first.
        let save = fe_save(false, &[(0, 0x16, 3, 0x40, HOUR, false), (1, 0x16, 2, 0, 2 * HOUR + 5 * 3600, false)], 1);
        assert_eq!(line(&read(r, &save, None).0), "Chapter 17 · Eliwood · game clock 2:05");
        // Lyn's tale: its own numbers, one mode; a side chapter keeps its x.
        let save = fe_save(false, &[(2, 8, 1, 0, 3600 * 40, false)], 2);
        assert_eq!(line(&read(r, &save, None).0), "Chapter 7x · Lyn · game clock 0:40");
        assert_eq!(line(&read(r, &fe_save(false, &[(0, 0, 1, 0, 0, false)], 0), None).0), "Prologue · Lyn · game clock 0:00");
        // A chapter Eliwood's story doesn't have: no chapter, never another's number.
        let save = fe_save(false, &[(0, 0x12, 2, 0, HOUR, false)], 0);
        assert_eq!(line(&read(r, &save, None).0), "Eliwood · game clock 1:00");
        let save = fe_save(false, &[(0, 0x2E, 2, 0x20, HOUR, false)], 0);
        assert_eq!(line(&read(r, &save, None).0), "Epilogue · Eliwood · game clock 1:00");
    }

    #[test]
    fn sacred_stones_says_the_route_and_its_three_modes() {
        let r = release_of(FireEmblem8, En);
        let save = fe_save(true, &[(1, 5, 1, 0, 3 * HOUR + 7 * 3600, true)], 1);
        assert_eq!(line(&read(r, &save, None).0), "Chapter 5x · game clock 3:07");
        let save = fe_save(true, &[(0, 0x19, 3, 0x40, 20 * HOUR, false)], 0);
        assert_eq!(line(&read(r, &save, None).0), "Chapter 12 · Ephraim · game clock 20:00");
        let save = fe_save(true, &[(0, 0x3D, 2, 0, HOUR, false)], 0);
        assert_eq!(line(&read(r, &save, None).0), "Chapter 11 · Eirika · game clock 1:00");
        // A tower floor or the creature campaign: the menu names a place, the line leaves the chapter out.
        let save = fe_save(true, &[(0, 0x24, 2, 0x04, HOUR, true)], 0);
        assert_eq!(line(&read(r, &save, None).0), "Eirika · game clock 1:00");
    }

    #[test]
    fn fire_emblem_believes_only_what_the_game_would_load() {
        let r = release_of(FireEmblem8, En);
        // A cartridge never saved on (all 0xFF), nothing at all, a cut-off file: nothing.
        assert_eq!(read(r, &vec![0xFFu8; 0x8000], None).0, None);
        assert_eq!(read(r, &[], None).0, None);
        let save = fe_save(true, &[(0, 3, 1, 0, HOUR, true)], 0);
        assert_eq!(read(r, &save[..0x4000], None).0, None);
        // One bit off in the game's block: its sum says damaged, and the game wouldn't load it.
        let mut broken = save.clone();
        broken[0x1000 + 0x200] ^= 1;
        assert_eq!(read(r, &broken, None).0, None);
        // A broken header: the game sees no saves at all.
        let mut broken = save.clone();
        broken[0x20] ^= 1;
        assert_eq!(read(r, &broken, None).0, None);
        // The seventh's save is not the eighth's (other magic numbers).
        assert_eq!(read(r, &fe_save(false, &[(0, 3, 2, 0, HOUR, false)], 0), None).0, None);
        // The last save damaged: the other one, as the file the game would still load.
        let mut two = fe_save(true, &[(0, 3, 1, 0, HOUR, true), (1, 7, 1, 0, 2 * HOUR, true)], 1);
        two[0x2800 + 0x300] ^= 1;
        assert_eq!(line(&read(r, &two, None).0), "Chapter 3 · game clock 1:00");
    }

    /// Donkey Kong Country's 2 KiB (`kind`: which of the three) with `files` (file, share, clock in frames), as each game
    /// writes them; the rest as an untouched cartridge has it (0x60).
    pub(crate) fn dkc_save(kind: Kind, files: &[(usize, u8, u32)]) -> Vec<u8> {
        let mut s = vec![0x60u8; 0x800];
        let words = |f: &[u8], from: usize, to: usize| (from..=to).step_by(2).fold((0u16, 0u16), |(a, x), w| (a.wrapping_add(u16le(f, w)), x ^ u16le(f, w)));
        for &(i, percent, frames) in files {
            match kind {
                DonkeyKong1 => {
                    let f = &mut s[8 + 2 * i * 0x154..8 + (2 * i + 1) * 0x154];
                    f.fill(0);
                    f[4..8].copy_from_slice(b"ARER");
                    f[8] = 0;
                    f[0x0E] = percent;
                    f[0x10 + i] = 0x7F; // levels done
                    let (sum, xor) = words(f, 4, 0x114);
                    f[0..2].copy_from_slice(&xor.to_le_bytes());
                    f[2..4].copy_from_slice(&sum.to_le_bytes());
                }
                DonkeyKong2 | DonkeyKong3 => {
                    let (at, size, last, clock, share) = if kind == DonkeyKong2 { (8, 0x2A8, 0x2A0, 6, 10) } else { (0x62, 0x28A, 0x288, 6 + 0x0A, 6 + 0x0E) };
                    let f = &mut s[at + i * size..at + (i + 1) * size];
                    f.fill(0);
                    f[4] = 0x52;
                    f[clock..clock + 4].copy_from_slice(&frames.to_le_bytes());
                    f[share] = percent;
                    f[0x40 + i] = 0x33;
                    let (sum, xor) = words(f, 6, last);
                    let sum = if kind == DonkeyKong3 { sum.max(1) } else { sum };
                    f[0..2].copy_from_slice(&sum.to_le_bytes());
                    f[2..4].copy_from_slice(&xor.to_le_bytes());
                }
                _ => unreachable!(),
            }
        }
        s
    }

    #[test]
    fn donkey_kong_country_shows_its_file_selects_share() {
        let one = release_of(DonkeyKong1, En);
        assert_eq!(line(&read(one, &dkc_save(DonkeyKong1, &[(1, 62, 0)]), None).0), "62% complete");
        let two = release_of(DonkeyKong2, En);
        assert_eq!(line(&read(two, &dkc_save(DonkeyKong2, &[(2, 102, 31 * HOUR + 12 * 3600)]), None).0), "102% complete · game clock 31:12");
        let three = release_of(DonkeyKong3, En);
        let save = dkc_save(DonkeyKong3, &[(0, 41, 6 * HOUR + 3 * 3600)]);
        let (p, _) = read(three, &save, None);
        assert_eq!(line(&p), "41% complete · game clock 6:03");
        assert_eq!(p.unwrap().meter(), Some(Meter::Share { done: 41, of: 105 }));
    }

    #[test]
    fn donkey_kong_country_follows_the_file_that_changed() {
        let r = release_of(DonkeyKong2, En);
        // Two files and no history: the save doesn't say which was played, so nothing rather than a guess.
        let before = dkc_save(DonkeyKong2, &[(0, 20, HOUR), (1, 50, HOUR)]);
        let (p, memory) = read(r, &before, None);
        assert_eq!(p, None);
        // File 1 saved again: that one.
        let after = dkc_save(DonkeyKong2, &[(0, 20, HOUR), (1, 53, 2 * HOUR)]);
        assert_eq!(line(&read(r, &after, Some(&memory)).0), "53% complete · game clock 2:00");
    }

    #[test]
    fn donkey_kong_country_believes_only_what_the_game_would_load() {
        for kind in [DonkeyKong1, DonkeyKong2, DonkeyKong3] {
            let r = release_of(kind, En);
            // Real never-saved cartridges (all 0x60), nothing, a cut-off file.
            assert_eq!(read(r, &vec![0x60u8; 0x800], None).0, None, "{kind:?}");
            assert_eq!(read(r, &[], None).0, None);
            let save = dkc_save(kind, &[(0, 30, HOUR)]);
            assert_eq!(read(r, &save[..0x400], None).0, None);
            // One bit off: the game calls the file damaged.
            let mut broken = save.clone();
            let at = match kind { DonkeyKong1 => 8 + 0x40, DonkeyKong2 => 8 + 0x100, _ => 0x62 + 0x100 };
            broken[at] ^= 1;
            assert_eq!(read(r, &broken, None).0, None, "{kind:?}");
            // A share the game can't count to.
            assert_eq!(read(r, &dkc_save(kind, &[(0, 200, HOUR)]), None).0, None, "{kind:?}");
        }
        // An erased first-game file ("NULL" where "ARER" was) is no file.
        let mut erased = dkc_save(DonkeyKong1, &[(0, 30, 0)]);
        erased[8 + 4..8 + 8].copy_from_slice(b"NULL");
        assert_eq!(read(release_of(DonkeyKong1, En), &erased, None).0, None);
        // The second game's file is not the third's: other places.
        assert_eq!(read(release_of(DonkeyKong3, En), &dkc_save(DonkeyKong2, &[(0, 30, HOUR)]), None).0, None);
    }

    /// Chrono Trigger's 8 KiB with `slots` (slot, the party's leader by number, its name, level, clock) and the slot
    /// saved last; the rest as an untouched cartridge has it (0x60, as a real file from a device).
    pub(crate) fn chrono_save(slots: &[(usize, u8, &str, u8, (u8, u8))], last: u8) -> Vec<u8> {
        let mut s = vec![0x60u8; 0x2000];
        for &(i, leader, name, level, (h, m)) in slots {
            let f = &mut s[i * 0xA00..(i + 1) * 0xA00];
            f.fill(0);
            f[0x580..0x583].copy_from_slice(&[leader, 0x80, 0x80]);
            let at = 0x5B0 + 6 * leader as usize;
            for (j, c) in name.bytes().enumerate() {
                f[at + j] = if c.is_ascii_uppercase() { c - b'A' + 0xA0 } else { c - b'a' + 0xBA };
            }
            f[0x200 + 0x50 * leader as usize + 0x12] = level;
            // The game's clock digits (`chrono_trigger`): minute units, minute tens, hour units, hour tens.
            f[0x5E5..0x5E9].copy_from_slice(&[m % 10, m / 10, h % 10, h / 10]);
            f[0x5E4] = 17;
            f[0x59C] = 3;
            let mut sum = 0u32;
            for w in (0..0x500).rev() {
                if sum > 0xFFFF {
                    sum -= 0xFFFF;
                }
                sum += u16le(f, 2 * w) as u32;
            }
            s[0x1FF0 + 2 * i..0x1FF2 + 2 * i].copy_from_slice(&(sum as u16).to_le_bytes());
            s[0x1FF8 + 2 * i..0x1FFA + 2 * i].copy_from_slice(&0xE41Bu16.to_le_bytes());
        }
        s[0x1FE0] = last;
        s
    }

    #[test]
    fn chrono_trigger_names_the_party_leader_and_the_clock() {
        let r = release_of(ChronoTrigger, En);
        assert_eq!(line(&read(r, &chrono_save(&[(0, 0, "Crono", 12, (5, 7))], 0), None).0), "Crono Lv. 12 · game clock 5:07");
        // The slot saved last; Lucca leading.
        let save = chrono_save(&[(0, 0, "Crono", 12, (5, 7)), (2, 2, "Lucca", 31, (17, 40))], 2);
        assert_eq!(line(&read(r, &save, None).0), "Lucca Lv. 31 · game clock 17:40");
        // A sum carrying over many times: big words throughout the slot.
        let mut heavy = chrono_save(&[(1, 1, "Marle", 40, (20, 0))], 1);
        for w in 0..0x100 {
            heavy[0xA00 + 0x700 + 2 * w] = 0xFF;
            heavy[0xA00 + 0x701 + 2 * w] = 0xFE;
        }
        let f = heavy[0xA00..0x1400].to_vec();
        let mut sum = 0u32;
        for w in (0..0x500).rev() {
            if sum > 0xFFFF {
                sum -= 0xFFFF;
            }
            sum += u16le(&f, 2 * w) as u32;
        }
        heavy[0x1FF2..0x1FF4].copy_from_slice(&(sum as u16).to_le_bytes());
        assert_eq!(line(&read(r, &heavy, None).0), "Marle Lv. 40 · game clock 20:00");
    }

    /// Chrono Trigger's slot `i` summed again after its bytes changed (`chrono_trigger`'s sum).
    fn chrono_resum(s: &mut [u8], i: usize) {
        let mut sum = 0u32;
        for w in (0..0x500).rev() {
            if sum > 0xFFFF {
                sum -= 0xFFFF;
            }
            sum += u16le(&s[i * 0xA00..], 2 * w) as u32;
        }
        s[0x1FF0 + 2 * i..0x1FF2 + 2 * i].copy_from_slice(&(sum as u16).to_le_bytes());
    }

    #[test]
    fn chrono_trigger_reads_the_clock_as_the_game_writes_it() {
        // The six clock bytes (0x5E3 on) of two saves the game itself wrote (snes9x, the USA ROM, 15.11.2026), with what
        // the game's own menu showed as TIME: frames, seconds, minute units, minute tens, hour units, hour tens. Read
        // as minutes at 0x5E5 and hours at 0x5E6 (Data Crystal's map), the first said "game clock 4:04".
        let r = release_of(ChronoTrigger, En);
        for (clock, shown) in [([0x02, 0x20, 4, 4, 8, 1], "Crono Lv. 32 · game clock 18:44"), ([0x2D, 0x25, 2, 0, 0, 0], "Crono Lv. 32 · game clock 0:02")] {
            let mut save = chrono_save(&[(0, 0, "Crono", 32, (0, 0))], 0);
            save[0x5E3..0x5E9].copy_from_slice(&clock);
            chrono_resum(&mut save, 0);
            assert_eq!(line(&read(r, &save, None).0), shown);
        }
        // A digit the game never writes (minute tens 6, an hour digit over 9): no line rather than a wrong clock.
        for (at, value) in [(0x5E6, 6u8), (0x5E8, 10), (0x5E5, 10)] {
            let mut save = chrono_save(&[(0, 0, "Crono", 32, (18, 44))], 0);
            save[at] = value;
            chrono_resum(&mut save, 0);
            assert_eq!(read(r, &save, None).0, None, "byte {at:#x} = {value}");
        }
        // The highest the menu shows.
        assert_eq!(line(&read(r, &chrono_save(&[(0, 0, "Crono", 99, (99, 59))], 0), None).0), "Crono Lv. 99 · game clock 99:59");
    }

    #[test]
    fn chrono_trigger_believes_only_what_the_game_would_load() {
        let r = release_of(ChronoTrigger, En);
        // A real file from a device, never saved on (all 0x60), and an empty one: nothing.
        assert_eq!(read(r, &vec![0x60u8; 0x2000], None).0, None);
        assert_eq!(read(r, &vec![0u8; 0x2000], None).0, None, "zeros add up to 0, but no slot is marked as used");
        assert_eq!(read(r, &[], None).0, None);
        let mut broken = chrono_save(&[(0, 0, "Crono", 12, (5, 7))], 0);
        broken[0x300] ^= 1;
        assert_eq!(read(r, &broken, None).0, None);
        // A sum taken front to back instead (the editors' test saves tell the two apart): no line.
        let mut forward = chrono_save(&[(0, 0, "Crono", 12, (5, 7))], 0);
        forward[0x9FE] = 0xFF;
        forward[0x9FF] = 0xFF;
        forward[0x10] = 0x02;
        let (mut back, mut front) = (0u32, 0u32);
        for w in (0..0x500).rev() {
            if back > 0xFFFF {
                back -= 0xFFFF;
            }
            back += u16le(&forward, 2 * w) as u32;
        }
        for w in 0..0x500 {
            if front > 0xFFFF {
                front -= 0xFFFF;
            }
            front += u16le(&forward, 2 * w) as u32;
        }
        assert_ne!(back as u16, front as u16);
        forward[0x1FF0..0x1FF2].copy_from_slice(&(front as u16).to_le_bytes());
        assert_eq!(read(r, &forward, None).0, None);
    }

    /// Golden Sun's 64 KiB flash (`lost_age`: The Lost Age) with `records` (record place, file number, count, leader's
    /// name, level, clock in frames); the rest erased flash (0xFF).
    pub(crate) fn golden_sun_save(lost_age: bool, records: &[(usize, u8, u16, &str, u8, u32)]) -> Vec<u8> {
        let (size, summed) = if lost_age { (0x3000, 0x3000) } else { (0x1000, 0xFF8) };
        let mut s = vec![0xFFu8; 0x10000];
        for &(k, number, count, name, level, frames) in records {
            let r = &mut s[k * size..(k + 1) * size];
            r.fill(0);
            r[..7].copy_from_slice(b"CAMELOT");
            r[7] = number;
            r[0xA..0xC].copy_from_slice(&count.to_le_bytes());
            r[0x10..0x10 + name.len()].copy_from_slice(&name.bytes().collect::<Vec<_>>());
            r[0x10 + 0x0C] = level;
            r[0x10 + 0x10..0x10 + 0x14].copy_from_slice(&frames.to_le_bytes());
            r[0x10 + 0x500] = 0x42;
            r[size - 4] = 0x99; // past the first game's sum
            let sum = r[0x10..summed].iter().fold(0u32, |a, b| a + *b as u32) as u16;
            r[8..10].copy_from_slice(&sum.to_le_bytes());
        }
        s
    }

    #[test]
    fn golden_sun_names_the_leader_his_level_and_the_clock() {
        let gs = release_of(GoldenSun, En);
        assert_eq!(line(&read(gs, &golden_sun_save(false, &[(0, 0, 4, "Isaac", 23, 12 * HOUR + 5 * 3600)]), None).0), "Isaac Lv. 23 · game clock 12:05");
        // Two records of one file: the higher count is the newer save, wherever it stands.
        let save = golden_sun_save(false, &[(1, 2, 7, "Isaac", 11, HOUR), (9, 2, 8, "Isaac", 12, 2 * HOUR)]);
        assert_eq!(line(&read(gs, &save, None).0), "Isaac Lv. 12 · game clock 2:00");
        // The newer damaged: the older, as the game falls back to it.
        let mut damaged = save.clone();
        damaged[9 * 0x1000 + 0x300] ^= 1;
        assert_eq!(line(&read(gs, &damaged, None).0), "Isaac Lv. 11 · game clock 1:00");
        let tla = release_of(GoldenSunLostAge, En);
        assert_eq!(line(&read(tla, &golden_sun_save(true, &[(3, 1, 2, "Felix", 37, 30 * HOUR)]), None).0), "Felix Lv. 37 · game clock 30:00");
        // The German release's own spelling, in its letters.
        let de = release_of(GoldenSun, De);
        let mut save = golden_sun_save(false, &[(0, 0, 1, "Isaac", 5, HOUR)]);
        save[0x10..0x15].copy_from_slice(b"Iv\xE1n\0");
        let sum = save[0x10..0xFF8].iter().fold(0u32, |a, b| a + *b as u32) as u16;
        save[8..10].copy_from_slice(&sum.to_le_bytes());
        assert_eq!(line(&read(de, &save, None).0), "Iván Lv. 5 · game clock 1:00");
    }

    #[test]
    fn golden_sun_believes_only_what_the_game_would_load() {
        let gs = release_of(GoldenSun, En);
        assert_eq!(read(gs, &vec![0xFFu8; 0x10000], None).0, None, "erased flash");
        assert_eq!(read(gs, &[], None).0, None);
        let save = golden_sun_save(false, &[(0, 0, 4, "Isaac", 23, HOUR)]);
        assert_eq!(read(gs, &save[..0x8000], None).0, None);
        let mut broken = save.clone();
        broken[0x400] ^= 1;
        assert_eq!(read(gs, &broken, None).0, None);
        // The last 8 bytes are outside the first game's sum; The Lost Age's sum takes its whole record.
        let mut tail = save.clone();
        tail[0xFFA] ^= 1;
        assert_eq!(line(&read(gs, &tail, None).0), "Isaac Lv. 23 · game clock 1:00");
        let mut tail = golden_sun_save(true, &[(0, 0, 4, "Felix", 23, HOUR)]);
        tail[0x2FFA] ^= 1;
        assert_eq!(read(release_of(GoldenSunLostAge, En), &tail, None).0, None);
        // A file started but empty (level 0), and the record of number 3 (not a file): nothing.
        assert_eq!(read(gs, &golden_sun_save(false, &[(0, 0, 4, "Isaac", 0, HOUR)]), None).0, None);
        assert_eq!(read(gs, &golden_sun_save(false, &[(0, 3, 4, "Isaac", 9, HOUR)]), None).0, None);
    }

    /// Kirby & the Amazing Mirror's save with `worlds` (file, shards' bits, rooms seen), each block written twice.
    pub(crate) fn kirby_save(worlds: &[(usize, u8, u8)]) -> Vec<u8> {
        // The cartridge's 32 KiB SRAM; what the game never writes stays erased.
        let mut s = vec![0xFFu8; 0x8000];
        let put = |s: &mut Vec<u8>, at: usize, data: &[u8]| {
            let a = (0..data.len() / 2).fold(0u16, |a, w| a.wrapping_add(u16le(data, 2 * w)));
            for (i, v) in [a, !a, (!a).wrapping_add(1), 0].into_iter().enumerate() {
                s[at + 2 * i..at + 2 * i + 2].copy_from_slice(&v.to_le_bytes());
            }
            s[at + 8..at + 8 + data.len()].copy_from_slice(data);
        };
        for k in 0..2 {
            put(&mut s, k * 12, &[0, 0, 0, 0]);
        }
        for i in 0..3 {
            let mut w = vec![0u8; 0x30C];
            if let Some(&(_, shards, rooms)) = worlds.iter().find(|x| x.0 == i) {
                w[0xA0] = rooms;
                w[0x20 + 0x80 + 0x23E + 0x10] = shards;
                w[0x20 + 0x80 + 0x23E] = 0x0F; // chests
            }
            for k in [2 * i, 2 * i + 1] {
                put(&mut s, 24 + k * (8 + 0x30C), &w);
            }
        }
        s
    }

    #[test]
    fn kirby_counts_the_mirror_shards() {
        let r = release_of(KirbyMirror, En);
        let (p, _) = read(r, &kirby_save(&[(1, 0b0010_1101, 3)]), None);
        assert_eq!(line(&p), "4 of 8 mirror shards");
        assert_eq!(p.unwrap().meter(), Some(Meter::Marks { done: 4, of: 8 }));
        // Just started, no shard yet: still a file, and it says so.
        assert_eq!(line(&read(r, &kirby_save(&[(0, 0, 1)]), None).0), "0 of 8 mirror shards");
        // The first copy damaged: the second, as the game reads it.
        let mut save = kirby_save(&[(2, 0xFF, 9)]);
        save[24 + 4 * (8 + 0x30C) + 8 + 0x50] ^= 1;
        assert_eq!(line(&read(r, &save, None).0), "8 of 8 mirror shards");
        // Both damaged: nothing.
        save[24 + 5 * (8 + 0x30C) + 8 + 0x50] ^= 1;
        assert_eq!(read(r, &save, None).0, None);
    }

    #[test]
    fn kirby_shows_nothing_without_a_played_file() {
        let r = release_of(KirbyMirror, En);
        // Three fresh files the game wrote at its first start (all zeros, each with its check): nothing to say.
        assert_eq!(read(r, &kirby_save(&[]), None).0, None);
        assert_eq!(read(r, &vec![0xFFu8; 0x10000], None).0, None);
        assert_eq!(read(r, &[], None).0, None);
        // Two played files and no history: which one isn't known yet; the next save tells.
        let (p, memory) = read(r, &kirby_save(&[(0, 1, 2), (1, 3, 2)]), None);
        assert_eq!(p, None);
        assert_eq!(line(&read(r, &kirby_save(&[(0, 1, 2), (1, 7, 3)]), Some(&memory)).0), "3 of 8 mirror shards");
    }

    fn line(p: &Option<Progress>) -> String {
        p.as_ref().map_or("(nothing)".into(), |p| p.parts().join(" · "))
    }

    #[test]
    fn red_says_badges_the_first_pokemon_and_the_clock() {
        let save = gen1_save(&[("CHARIZARD", 45), ("PIKACHU", 30)], 0b0111_1111, (31, 12));
        assert_eq!(line(&read(release_of(Gen1, En), &save, None).0), "7 badges · Charizard Lv. 45 · game clock 31:12");
        // The German game's own name, umlauts and all.
        let save = gen1_save(&[("GLURAK", 45)], 0xFF, (31, 2));
        assert_eq!(line(&read(release_of(Gen1, De), &save, None).0), "8 badges · Glurak Lv. 45 · game clock 31:02");
    }

    #[test]
    fn a_name_the_player_gave_keeps_its_own_spelling() {
        let save = gen1_save(&[("Sparky", 12)], 0, (1, 5));
        assert_eq!(line(&read(release_of(Gen1, En), &save, None).0), "No badges yet · Sparky Lv. 12 · game clock 1:05");
        for (raw, shown) in [("MR.MIME", "Mr.Mime"), ("FARFETCH'D", "Farfetch'd"), ("HO-OH", "Ho-Oh"), ("PORYGON2", "Porygon2"), ("ÄRGER", "Ärger")] {
            assert_eq!(shown_name(raw), shown);
        }
    }

    #[test]
    fn one_badge_and_a_save_before_the_first_pokemon() {
        let save = gen1_save(&[], 1, (0, 9));
        assert_eq!(line(&read(release_of(Gen1, En), &save, None).0), "1 badge · game clock 0:09");
    }

    #[test]
    fn gold_and_crystal_count_kanto_badges_and_skip_an_egg() {
        let save = gen2_save(false, &[("EGG", 5, true), ("TYPHLOSION", 52, false)], (0xFF, 0b111), (40, 7));
        assert_eq!(line(&read(release_of(GoldSilver, En), &save, None).0), "11 badges · Typhlosion Lv. 52 · game clock 40:07");
        let save = gen2_save(true, &[("TOTODILE", 9, false)], (1, 0), (2, 30));
        assert_eq!(line(&read(release_of(Crystal, De), &save, None).0), "1 badge · Totodile Lv. 9 · game clock 2:30");
        // Gold's layout is not Crystal's: the same bytes read as Crystal fail its checksum.
        let gold = gen2_save(false, &[("TOTODILE", 9, false)], (1, 0), (2, 30));
        assert_eq!(read(release_of(Crystal, En), &gold, None).0, None);
    }

    #[test]
    fn gold_and_crystal_tell_the_pictures_the_team_and_johtos_badges() {
        let save = gen2_save(true, &[("EGG", 5, true), ("CYNDAQUIL", 12, false), ("PIDGEY", 4, false)], (0b101, 0xFF), (3, 0));
        let Some(Progress::Pokemon { art, .. }) = read(release_of(Crystal, En), &save, None).0 else { panic!("no progress") };
        assert_eq!(art, TeamArt { team: vec![0xFD, 156, 157], badges: 0b101 });
    }

    #[test]
    fn emerald_fire_red_and_ruby_read_the_newer_copy() {
        let save = gen3_save(Emerald, &[("BLAZIKEN", 61, false)], 6, (24, 40), 50);
        assert_eq!(line(&read(release_of(Emerald, En), &save, None).0), "6 badges · Blaziken Lv. 61 · game clock 24:40");
        let save = gen3_save(FireRedLeafGreen, &[("EI", 1, true), ("GLURAK", 45, false)], 8, (31, 12), 9);
        assert_eq!(line(&read(release_of(FireRedLeafGreen, De), &save, None).0), "8 badges · Glurak Lv. 45 · game clock 31:12");
        let save = gen3_save(RubySapphire, &[("Mudkip", 7, false)], 0, (0, 45), 3);
        assert_eq!(line(&read(release_of(RubySapphire, Es), &save, None).0), "No badges yet · Mudkip Lv. 7 · game clock 0:45");
    }

    /// The pictures' data: each Pokémon's species unscrambled (an egg is 412) and which badges are won; a Pokémon whose
    /// own checksum fails leaves the whole row out rather than show a wrong one.
    #[test]
    fn the_team_and_the_badges_for_the_pictures() {
        let save = gen3_save(Emerald, &[("EI", 1, true), ("TORCHIC", 12, false), ("PIKACHU", 9, false)], 3, (1, 0), 4);
        let Some(Progress::Pokemon { art, .. }) = read(release_of(Emerald, En), &save, None).0 else { panic!() };
        assert_eq!(art, TeamArt { team: vec![412, 281, 282], badges: 0b111 });
        let mut broken = save.clone();
        for slot in 0..2 {
            for k in 0..SECTORS {
                let base = (slot * SECTORS + k) * SECTOR;
                if u16le(&broken, base + 0xFF4) == 1 {
                    broken[base + 0x238 + 100 + 0x1C] ^= 1;
                    let sum = (0..SECTOR_DATA / 4).fold(0u32, |a, w| a.wrapping_add(u32le(&broken[base..], w * 4)));
                    let sum = (sum as u16).wrapping_add((sum >> 16) as u16);
                    broken[base + 0xFF6..base + 0xFF8].copy_from_slice(&sum.to_le_bytes());
                }
            }
        }
        let Some(Progress::Pokemon { art, lead, .. }) = read(release_of(Emerald, En), &broken, None).0 else { panic!() };
        assert!(art.team.is_empty() && lead.is_some(), "no team row, the line stays");
    }

    #[test]
    fn a_damaged_newer_copy_falls_back_to_the_older_one_as_the_game_does() {
        let older = gen3_save(Emerald, &[("TORCHIC", 10, false)], 1, (3, 0), 7);
        let mut save = gen3_save(Emerald, &[("COMBUSKEN", 20, false)], 2, (6, 0), 7);
        // The first copy keeps the older play; the newer one is cut by a write that never finished.
        save[..SECTORS * SECTOR].copy_from_slice(&older[..SECTORS * SECTOR]);
        assert_eq!(line(&read(release_of(Emerald, En), &save, None).0), "2 badges · Combusken Lv. 20 · game clock 6:00");
        save[SECTORS * SECTOR + 0x123] ^= 0x40;
        assert_eq!(line(&read(release_of(Emerald, En), &save, None).0), "1 badge · Torchic Lv. 10 · game clock 3:00");
    }

    #[test]
    fn super_metroid_counts_items_as_its_ending_does() {
        // 5 energy tanks, 1 reserve, 20 missiles, 10 supers, 5 power bombs (13), morph, bombs, charge and ice (4).
        let save = metroid_save(1, (599, 100, 20, 10, 5), 0x0004 | 0x1000, 0x1000 | 0x0002, (4, 31));
        assert_eq!(line(&read(release_of(SuperMetroid, En), &save, None).0), "17% items · game clock 4:31");
        let full = metroid_save(0, (1499, 400, 230, 50, 50), 0xF32F, 0x100F, (2, 50));
        assert_eq!(line(&read(release_of(SuperMetroid, En), &full, None).0), "100% items · game clock 2:50");
    }

    #[test]
    fn all_stars_reads_super_mario_worlds_files_where_it_keeps_them() {
        let r = release_of(AllStarsWorld, En);
        let world = mario_save([Some(6), None, None]);
        let mut s = vec![0u8; 0x2000];
        s[0x1000..0x1000 + 0x8F].copy_from_slice(&world[..0x8F]);
        s[0x123C..0x123C + 0x8F].copy_from_slice(&world[..0x8F]);
        assert_eq!(line(&read(r, &s, None).0), "6 of 96 exits");
        s[0x1000] ^= 1;
        assert_eq!(line(&read(r, &s, None).0), "6 of 96 exits", "the copy when the file is damaged");
        let mut plain = vec![0u8; 0x2000];
        plain[..0x800].copy_from_slice(&world);
        assert_eq!(read(r, &plain, None).0, None, "Super Mario World's own save isn't All-Stars'");
        assert!(worth_checking("snes", 5 << 19, false) && worth_checking("snes", (3 << 20) + 512, false));
        // The cartridge has a fourth file, D, and says at 0x0E which file was chosen last (in saves the game wrote,
        // 15.11.: the file select's cursor starts there).
        let file = |exits: u8| mario_save([Some(exits), None, None])[..0x8F].to_vec();
        let mut d = vec![0u8; 0x2000];
        d[0x11AD..0x11AD + 0x8F].copy_from_slice(&file(47));
        assert_eq!(line(&read(r, &d, None).0), "47 of 96 exits", "file D alone");
        d[0x1000..0x1000 + 0x8F].copy_from_slice(&file(6));
        d[0x0E] = 3;
        assert_eq!(line(&read(r, &d, None).0), "47 of 96 exits", "A and D, D chosen last");
        d[0x0E] = 0;
        assert_eq!(line(&read(r, &d, None).0), "6 of 96 exits", "A and D, A chosen last");
    }

    #[test]
    fn mario_world_shows_the_file_being_played() {
        let save = mario_save([Some(43), None, None]);
        let (p, m) = read(release_of(MarioWorld, En), &save, None);
        assert_eq!(line(&p), "43 of 96 exits");
        // A second file is started and saved: that one changed, so that one is being played.
        let two = mario_save([Some(43), Some(5), None]);
        let (p, m) = read(release_of(MarioWorld, En), &two, Some(&m));
        assert_eq!(line(&p), "5 of 96 exits");
        // Read again unchanged: still the second.
        assert_eq!(line(&read(release_of(MarioWorld, En), &two, Some(&m)).0), "5 of 96 exits");
        // Two files and nothing to go by: nothing rather than a guess.
        assert_eq!(read(release_of(MarioWorld, En), &two, None).0, None);
    }

    #[test]
    fn a_link_to_the_past_counts_pendants_then_crystals() {
        let save = zelda_save([None, Some((0b101, 0, 6, 2)), None]);
        assert_eq!(line(&read(release_of(LinkToThePast, En), &save, None).0), "2 of 3 pendants · 6 hearts");
        let save = zelda_save([Some((0b111, 0b0010_0101, 14, 3)), None, None]);
        assert_eq!(line(&read(release_of(LinkToThePast, De), &save, None).0), "3 of 7 crystals · 14 hearts");
    }

    /// Hacks, translations and other revisions show nothing: their ROMs aren't in the list, and a save that isn't the
    /// game's own (a hack saving elsewhere, a damaged file, a value the game can't have) fails its checks.
    #[test]
    fn anything_unsure_shows_nothing() {
        assert!(release(0x1234_5678, None).is_none(), "an unknown ROM (a hack, a translation) is not read");
        assert!(release(0x0000_0000, Some(0xB19ED489)).is_some(), "a SNES file with a copier header is known by its other sum");
        let mut save = gen1_save(&[("CHARIZARD", 45)], 3, (1, 1));
        save[0x2602] ^= 1;
        assert_eq!(read(release_of(Gen1, En), &save, None).0, None, "a changed byte fails the game's checksum");
        let mut save = gen1_save(&[("CHARIZARD", 45)], 3, (1, 1));
        save[0x2F2C + 8 + 0x21] = 140;
        let sum = save[0x2598..0x3523].iter().fold(0u8, |a, b| a.wrapping_add(*b));
        save[0x3523] = !sum;
        assert_eq!(read(release_of(Gen1, En), &save, None).0, None, "level 140 doesn't exist, even with a right checksum");
        for kind in [Gen1, GoldSilver, Crystal, Emerald, RubySapphire, FireRedLeafGreen, SuperMetroid, ZeroMission, MarioWorld, LinkToThePast, Mario64, Ocarina, PaperMario, MarioKart64, StarFox64, DiddyKongRacing, FinalFantasy6, EarthBound, LinksAwakening, MinishCap, AllStarsWorld, OracleOfAges, OracleOfSeasons, MajorasMask] {
            let r = release_of(kind, En);
            for blank in [vec![0u8; 0x20000], vec![0xFFu8; 0x20000], vec![0u8; 100]] {
                assert_eq!(read(r, &blank, None).0, None, "{kind:?}: an empty or short file");
            }
        }
        // Every list entry's ROM is told apart from every other.
        let mut crcs: Vec<u32> = RELEASES.iter().map(|r| r.crc).collect();
        crcs.sort_unstable();
        crcs.dedup();
        assert_eq!(crcs.len(), RELEASES.len());
    }

    #[test]
    fn a_japanese_name_is_left_out_not_shown_half() {
        // A Pokémon traded in from a Japanese game: kana bytes in its name.
        let mut save = gen3_save(Emerald, &[("PIKACHU", 30, false)], 4, (9, 9), 1);
        for slot in 0..2 {
            for k in 0..SECTORS {
                let base = (slot * SECTORS + k) * SECTOR;
                if u16le(&save, base + 0xFF4) == 1 {
                    save[base + 0x238 + 0x08] = 0x50; // a katakana byte
                    let sum = (0..SECTOR_DATA / 4).fold(0u32, |a, w| a.wrapping_add(u32le(&save[base..], w * 4)));
                    let sum = (sum as u16).wrapping_add((sum >> 16) as u16);
                    save[base + 0xFF6..base + 0xFF8].copy_from_slice(&sum.to_le_bytes());
                }
            }
        }
        assert_eq!(line(&read(release_of(Emerald, En), &save, None).0), "4 badges · game clock 9:09");
    }

    /// The thread reads a save the first time a game is looked at; on a Brick or an H700 that must stay a blink, not
    /// a stall of the card. The largest save (GBA flash, both copies checked) a hundred times.
    #[test]
    fn reading_the_largest_save_is_quick() {
        let save = gen3_save(Emerald, &[("BLAZIKEN", 61, false)], 6, (24, 40), 50);
        let r = release_of(Emerald, En);
        let t = crate::testutil::clock::CpuInstant::now();
        for _ in 0..100 {
            assert!(read(r, &save, None).0.is_some());
        }
        // About 0.1 ms each on the build computer; a hundred under 200 ms leaves room for a core ten times slower.
        assert!(t.elapsed() < std::time::Duration::from_millis(200), "{:?} for 100 reads", t.elapsed());
        // The DS's 512 KiB: both general blocks (62 KiB each) through their CRC, six Pokémon unscrambled.
        let team: &[(&str, u8, bool)] = &[("CYNDAQUIL", 5, false), ("A", 5, false), ("B", 5, false), ("C", 5, false), ("D", 5, false), ("E", 5, false)];
        let save = gen4_save(HeartGoldSoulSilver, [Some(((1, 1), team, (1, 0), (1, 0))), Some(((2, 1), team, (1, 0), (1, 0)))]);
        let r = release_of(HeartGoldSoulSilver, En);
        let t = crate::testutil::clock::CpuInstant::now();
        for _ in 0..100 {
            assert!(read(r, &save, None).0.is_some());
        }
        assert!(t.elapsed() < std::time::Duration::from_millis(200), "{:?} for 100 DS reads", t.elapsed());
    }

    #[test]
    fn only_files_of_the_right_size_are_read_for_their_checksum() {
        assert!(worth_checking("gba", 4 << 20, false), "Advance Wars USA");
        assert!(worth_checking("gba", 16 << 20, false) && worth_checking("gba", 8 << 20, false), "Pokémon, Zero Mission");
        assert!(worth_checking("gba", 32 << 20, false), "Pokémon Mystery Dungeon, Mother 3");
        assert!(!worth_checking("gba", 64 << 20, false));
        assert!(worth_checking("snes", 2 << 20, false) && worth_checking("snes", (2 << 20) + 512, false), "Yoshi's Island, Secret of Mana");
        assert!(worth_checking("snes", (3 << 20) + 512, false), "Super Metroid with a copier header");
        assert!(worth_checking("snes", 4 << 20, false), "Donkey Kong Country");
        assert!(worth_checking("gb", 512 << 10, false), "Super Mario Land 2");
        assert!(worth_checking("gbc", 2 << 20, false) && worth_checking("gb", 1 << 20, false));
        assert!(worth_checking("nes", 128 << 10, false) && worth_checking("nes", (128 << 10) + 16, false), "The Legend of Zelda (NES)");
        for size in [262_144, 262_160, 786_432, 786_448] {
            assert!(worth_checking("nes", size, false), "{size}: a 256 or 768 KiB cartridge, with an iNES header or without");
        }
        assert!(!worth_checking("nes", 512 << 10, false));
        assert!(!worth_checking("nes", 1 << 20, false) && !worth_checking("psx", 1 << 20, true));
        assert!(worth_checking("megadrive", 2 << 20, false) && worth_checking("genesis", 4 << 20, false), "Sonic 3 & Knuckles");
        assert!(worth_checking("gb", 77, true), "a zip says its checksum without being read");
    }

    /// Synthetic Sonic 3 & Knuckles lock-on save (`odd_mapped`: true for Genesis Plus GX odd-bus layout).
    pub(crate) fn s3k_save(slots: &[(usize, u8, u8, u8, u16, u8, u8)], odd_mapped: bool, use_backup_only: bool) -> Vec<u8> {
        let mut blk = [0u8; 0x54];
        for i in 0..8 {
            blk[i * 10] = 0x80; // empty slot
        }
        for &(idx, status, char_id, zone, em_word, lives, continues) in slots {
            let s = &mut blk[idx * 10..(idx + 1) * 10];
            s[0] = status;
            s[2] = char_id << 4;
            s[3] = zone;
            s[6..8].copy_from_slice(&em_word.to_be_bytes());
            s[8] = lives;
            s[9] = continues;
        }
        blk[0x50..0x52].copy_from_slice(&0x4244u16.to_be_bytes());
        let csum = s3k_checksum(&blk).expect("0x54-byte S3K block");
        blk[0x52..0x54].copy_from_slice(&csum.to_be_bytes());

        let logical_off = if use_backup_only { 0x196usize } else { 0x140usize };
        if odd_mapped {
            let mut raw = vec![0xFFu8; 0x400];
            for (k, &b) in blk.iter().enumerate() {
                raw[2 * (logical_off + k) + 1] = b;
            }
            raw
        } else {
            let mut raw = vec![0xFFu8; 0x400];
            raw[logical_off..logical_off + 0x54].copy_from_slice(&blk);
            raw
        }
    }

    /// Synthetic Castlevania: Aria of Sorrow 32 KiB SRAM.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn aos_save(
        user_slot: usize,
        name: &str,
        character: u8,
        level: u8,
        hp: (i16, u16),
        gold: u32,
        souls: u16,
        map_tenths: u16,
        frames: u32,
        clear_and_diff: u8,
    ) -> Vec<u8> {
        let mut s = vec![0u8; 0x8000];
        s[..16].copy_from_slice(b"CASTLEVANIA2-010");
        let base = 0x10 + user_slot * 0x8F8;
        let sub = &mut s[base..base + 0x47C];
        sub[0x008..0x00A].copy_from_slice(&souls.to_le_bytes());
        sub[0x00A] = character;
        sub[0x01D] = level;
        sub[0x01E..0x020].copy_from_slice(&hp.0.to_le_bytes());
        sub[0x022..0x024].copy_from_slice(&hp.1.to_le_bytes());
        sub[0x034..0x038].copy_from_slice(&gold.to_le_bytes());
        for (i, b) in name.bytes().enumerate().take(8) {
            sub[0x190 + i] = match b {
                b'A'..=b'Z' => 0x02 + (b - b'A'),
                b' ' => 0x23,
                b'0'..=b'9' => 0x24 + (b - b'0'),
                _ => 0x02,
            };
        }
        sub[0x19C] = level;
        sub[0x19D] = clear_and_diff;
        sub[0x1A0] = character;
        sub[0x1A2..0x1A4].copy_from_slice(&map_tenths.to_le_bytes());
        sub[0x1A4..0x1A8].copy_from_slice(&gold.to_le_bytes());
        sub[0x1A8..0x1AC].copy_from_slice(&frames.to_le_bytes());
        s
    }

    /// Synthetic Yoshi's Island Super FX SRAM (`total_len`: 0x8000 or 0x10000).
    pub(crate) fn yoshi_save(slots: &[(usize, u8, usize, usize)], total_len: usize) -> Vec<u8> {
        let mut s = vec![0u8; total_len.max(0x8000)];
        // Initialize all 3 slots with valid empty checksums and 0x80 bonus sentinels in indices 9..12.
        for i in 0..3 {
            let off = 0x7C00 + i * 0x68;
            s[off] = 3;
            for w in 0..6 {
                for b in 9..12 {
                    s[off + 3 + w * 12 + b] = 0x80;
                }
            }
            let c = yoshi_checksum(&s[off..off + 0x68]).expect("0x68-byte Yoshi slot");
            s[0x7E70 + i * 2..0x7E72 + i * 2].copy_from_slice(&c.to_le_bytes());
            let boff = 0x7D38 + i * 0x68;
            let copy = s[off..off + 0x68].to_vec();
            s[boff..boff + 0x68].copy_from_slice(&copy);
            s[0x7E76 + i * 2..0x7E78 + i * 2].copy_from_slice(&c.to_le_bytes());
        }
        for &(i, lives, beaten, perfect) in slots {
            let off = 0x7C00 + i * 0x68;
            s[off] = lives;
            let mut rem_b = beaten;
            let mut rem_p = perfect;
            for w in 0..6 {
                for st in 0..9 {
                    let mut v = 0u8;
                    if rem_b > 0 {
                        v |= 0x80;
                        rem_b -= 1;
                    }
                    if rem_p > 0 {
                        v |= 100;
                        rem_p -= 1;
                    } else if v != 0 {
                        v |= 85;
                    }
                    s[off + 3 + w * 12 + st] = v;
                }
            }
            let c = yoshi_checksum(&s[off..off + 0x68]).expect("0x68-byte Yoshi slot");
            s[0x7E70 + i * 2..0x7E72 + i * 2].copy_from_slice(&c.to_le_bytes());
            let boff = 0x7D38 + i * 0x68;
            let copy = s[off..off + 0x68].to_vec();
            s[boff..boff + 0x68].copy_from_slice(&copy);
            s[0x7E76 + i * 2..0x7E78 + i * 2].copy_from_slice(&c.to_le_bytes());
        }
        s
    }

    /// Synthetic Secret of Mana 8 KiB SRAM.
    pub(crate) fn som_save(slots: &[(usize, &[(&str, u8, u16, u16)], u8, u32, u8, u8)]) -> Vec<u8> {
        const SEED_POS: [(usize, u8); 8] = [(0xCB, 4), (0xCB, 0), (0xCC, 4), (0xCC, 0), (0xCD, 4), (0xCD, 0), (0xCE, 4), (0xCE, 0)];
        let mut s = vec![0u8; 0x2000];
        for &(idx, party, seeds_count, gp, slot_sc, total_sc) in slots {
            let sl = &mut s[idx * 0x400..(idx + 1) * 0x400];
            sl[0x00] = 0xC5;
            sl[0x2BB] = 0x3A;
            sl[0x6D] = (gp & 0xFF) as u8;
            sl[0x6E] = ((gp >> 8) & 0xFF) as u8;
            sl[0x6F] = ((gp >> 16) & 0xFF) as u8;
            for &(off, bit) in SEED_POS.iter().take(seeds_count as usize) {
                sl[off] |= 1 << bit;
            }
            for (i, &(name, lv, cur_hp, max_hp)) in party.iter().take(3).enumerate() {
                sl[0x283 + i * 6] = 1;
                for (j, b) in name.bytes().enumerate().take(6) {
                    sl[0x03 + i * 0x0C + j] = match b {
                        b'A'..=b'Z' => 0x9B + (b - b'A'),
                        b'a'..=b'z' => 0xB5 + (b - b'a'),
                        b' ' => 0x80,
                        _ => 0x9B,
                    };
                }
                let p = 0x103 + i * 0x80;
                sl[p + 1] = lv.saturating_sub(1);
                sl[p + 2..p + 4].copy_from_slice(&cur_hp.to_le_bytes());
                sl[p + 4..p + 6].copy_from_slice(&max_hp.to_le_bytes());
            }
            sl[0x2B7] = slot_sc;
            sl[0x2B8] = total_sc;
            let sum = sl[0x03..0x2BB].iter().fold(0u16, |a, &b| a.wrapping_add(b as u16));
            sl[0x01..0x03].copy_from_slice(&sum.to_le_bytes());
            let mirror = sl.to_vec();
            s[(idx + 4) * 0x400..(idx + 5) * 0x400].copy_from_slice(&mirror);
        }
        s
    }

    /// Synthetic The Legend of Zelda (NES) 8 KiB battery RAM.
    pub(crate) fn zelda1_save(slots: &[(usize, bool, u8, u8, u8, u8, u8, u8)]) -> Vec<u8> {
        let mut s = vec![0u8; 0x2000];
        for &(slot, active, hearts, triforce_mask, sword, rupees, deaths, quest) in slots {
            s[0x51E + slot] = 0x5A;
            s[0x521 + slot] = 0xA5;
            s[0x512 + slot] = if active { 1 } else { 0 };
            s[0x518 + slot] = deaths;
            s[0x51B + slot] = quest;
            let items = 0x01A + slot * 0x28;
            s[items] = sword;
            s[items + 0x16] = rupees;
            s[items + 0x18] = (hearts.saturating_sub(1) << 4) | hearts.saturating_sub(1);
            s[items + 0x1A] = triforce_mask;
            let csum = zelda1_checksum(&s, slot).expect("valid Zelda 1 slot");
            s[0x524 + slot * 2..0x526 + slot * 2].copy_from_slice(&csum.to_be_bytes());
        }
        s
    }

    /// Synthetic Super Mario Land 2: 6 Golden Coins 8 KiB SRAM.
    pub(crate) fn sml2_save(slots: &[Option<(u8, u8, u8, u16)>]) -> Vec<u8> {
        const COIN_OFFS: [usize; 6] = [0x0D, 0x11, 0x16, 0x19, 0x1F, 0x25];
        let to_bcd = |n: u8| ((n / 10) << 4) | (n % 10);
        let mut s = vec![0u8; 0x2000];
        for i in 0..3 {
            let sl = &mut s[i * 0x50..(i + 1) * 0x50];
            sl[0x46..0x4A].copy_from_slice(&[0x12, 0x34, 0x56, 0x78]);
            if let Some(Some((coins_got, stages, lives, total_coins))) = slots.get(i) {
                for &off in COIN_OFFS.iter().take((*coins_got as usize).min(6)) {
                    sl[off] = 0x80;
                }
                sl[0x40] = to_bcd((total_coins % 100) as u8);
                sl[0x41] = to_bcd((total_coins / 100) as u8);
                sl[0x42] = to_bcd(*stages);
                sl[0x43] = to_bcd(*lives);
                sl[0x45] = sl[0x00..=0x44].iter().fold(0u8, |a, &b| a.wrapping_add(b));
            } else {
                // Authentic empty pipe slot: lives=5, stored checksum=2 (fails 0x05 != 0x02).
                sl[0x43] = 5;
                sl[0x45] = 2;
            }
        }
        s
    }

    /// Synthetic Advance Wars 64 KiB flash.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn aw_save(sectors: &[(usize, u32, u8, u32, u16, u8, u8, u8, u8)]) -> Vec<u8> {
        let mut s = vec![0xFFu8; 0x10000];
        s[0xF000..0xF004].copy_from_slice(b"wars");
        for &(sec_idx, save_count, progression, points, coins, ft_cleared, camp_cleared, war_room, cos) in sectors {
            let sec = &mut s[sec_idx * 0x1000..(sec_idx + 1) * 0x1000];
            sec.fill(0);
            sec[0x08..0x0C].copy_from_slice(&save_count.to_le_bytes());
            sec[0x50..0x52].copy_from_slice(&0x0518u16.to_le_bytes());
            for m in 0..(war_room as usize).min(20) {
                sec[0x52 + m * 0x28 + 2..0x52 + m * 0x28 + 4].copy_from_slice(&12u16.to_le_bytes());
            }
            sec[0x372..0x376].copy_from_slice(b"ANDY");
            sec[0x382..0x384].copy_from_slice(&coins.to_le_bytes());
            sec[0x386..0x38A].copy_from_slice(&points.to_le_bytes());
            sec[0x38F] = progression;
            sec[0x536..0x544].fill(0xFF);
            for f in 0..(ft_cleared as usize).min(14) {
                sec[0x536 + f] = 4; // A rank
            }
            sec[0x422..0x4AA].fill(0xFF);
            for m in 0..(camp_cleared as usize).min(34) {
                sec[0x422 + m * 4] = 5; // S rank
            }
            let co_bits_lo = cos.min(8);
            sec[0x560] = if co_bits_lo == 8 { 0xFF } else { (1u8 << co_bits_lo) - 1 };
            let extra = cos.saturating_sub(8);
            let mut hi = 0u8;
            if extra >= 1 { hi |= 0x01; }
            if extra >= 2 { hi |= 0x02; }
            if extra >= 3 { hi |= 0x08; }
            sec[0x561] = hi;
            let csum = aw_checksum(sec).expect("4 KiB AW sector");
            sec[0x06..0x08].copy_from_slice(&csum.to_le_bytes());
        }
        s
    }
}
