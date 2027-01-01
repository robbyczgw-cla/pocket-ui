//! The mini's words in the player's language. The language is Allium's own (`.allium/state/locale.json`, "de-DE"),
//! unless Settings → Language says otherwise. pocket-ui's table (`pocket_ui::i18n`) is set to it too, so the shared
//! parts speak it as well: the systems' names, "Played 2 h ago", the case-knows lines ("8 badges" "8 Orden").
//! The mini's own sentences are here, in English and German; in the other languages pocket-ui knows they come from its
//! table where it has them, else in English.

use pocket_ui::i18n::{self, Lang};

/// The languages Settings offers, in its order (Auto first, then by name).
pub const CHOICES: [Option<Lang>; 7] = [None, Some(Lang::En), Some(Lang::De), Some(Lang::Es), Some(Lang::Fr), Some(Lang::It), Some(Lang::Pt)];

/// Allium's language, from its locale file: "de-DE" → German; English when there is none or it is one the mini does
/// not offer (`CHOICES`).
pub fn allium_lang(allium_base: &std::path::Path) -> Lang {
    let text = std::fs::read_to_string(allium_base.join("state/locale.json")).unwrap_or_default();
    let lang = serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|v| v["lang"].as_str().map(str::to_string)).unwrap_or_default();
    if lang.is_empty() {
        return Lang::En;
    }
    // Only a language the mini offers: the others need fonts the app package does not carry (Japanese, Chinese,
    // Korean letters would be empty boxes).
    let l = Lang::from_locale(&lang.replace('-', "_"));
    if CHOICES.contains(&Some(l)) { l } else { Lang::En }
}

/// Sets the language for everything painted from now on.
pub fn set(lang: Lang) {
    i18n::set(lang);
}

pub fn lang() -> Lang {
    i18n::current()
}

/// The name of a choice of Settings → Language: "Automatic (Deutsch)", "English".
pub fn choice_name(c: Option<Lang>, auto: Lang) -> String {
    match c {
        None => format!("{} ({})", t("Automatic"), auto.name()),
        Some(l) => l.name().to_string(),
    }
}

/// `s` in the current language.
pub fn t(s: &str) -> String {
    let local = match lang() {
        Lang::De => german(s),
        Lang::En => None,
        other => local_name(other, s),
    };
    local.map(str::to_string).unwrap_or_else(|| i18n::tr(s))
}

/// "1 game", "12 games" ("1 Spiel", "12 Spiele").
pub fn games(n: usize) -> String {
    match (lang(), n) {
        (Lang::De, 1) => "1 Spiel".into(),
        (Lang::De, n) => format!("{n} Spiele"),
        (_, 1) => "1 game".into(),
        (_, n) => format!("{n} games"),
    }
}

/// "3 free places", "full" for the shelf when Shelf space is on.
pub fn free_places(n: u32) -> String {
    match (lang(), n) {
        (Lang::De, 0) => "Regal voll".into(),
        (Lang::De, 1) => "1 Platz frei".into(),
        (Lang::De, n) => format!("{n} Plätze frei"),
        (_, 0) => "Shelf full".into(),
        (_, 1) => "1 free place".into(),
        (_, n) => format!("{n} free places"),
    }
}

/// "5 min" (Settings › Sleep after).
pub fn minutes(n: i32) -> String {
    format!("{n} min")
}

/// "Played 3 h in all", for a game Allium counted time for and the mini has no session of.
pub fn played_in_all(d: &str) -> String {
    match lang() {
        Lang::De => format!("{d} gespielt"),
        _ => format!("Played {d} in all"),
    }
}

/// "Notes and 2 guides to read: L" on a game's card.
pub fn to_read(n: usize) -> String {
    match (lang(), n) {
        (Lang::De, 1) => "Etwas zu lesen: L".into(),
        (Lang::De, n) => format!("{n} Texte zu lesen: L"),
        (_, 1) => "Something to read: L".into(),
        (_, n) => format!("{n} things to read: L"),
    }
}

/// "Room for 20 games" (Settings → Shelf space).
pub fn room_for(n: u32) -> String {
    match lang() {
        Lang::De => format!("Platz für {n} Spiele"),
        _ => format!("Room for {n} games"),
    }
}

/// Mini settings absent from the shared table. German uses `german`.
fn local_name(lang: Lang, s: &str) -> Option<&'static str> {
    Some(match (lang, s) {
        (Lang::Fr, "Just Play") => "Au hasard",
        (Lang::It, "Just Play") => "Gioca ora",
        (Lang::Fr, "Search") => "Chercher",
        (Lang::Es, "Default look") => "Estilo base",
        (Lang::Fr, "Default look") => "Style de base",
        (Lang::It, "Default look") => "Stile di base",
        (Lang::Pt, "Default look") => "Estilo padrão",
        (Lang::Es, "Pixel Transparency") => "Transparencia píxel",
        (Lang::Fr, "Pixel Transparency") => "Transparence pixel",
        (Lang::It, "Pixel Transparency") => "Trasparenza pixel",
        (Lang::Pt, "Pixel Transparency") => "Transparência pixel",
        (Lang::Es, "Firefly") => "Luciérnaga",
        (Lang::Fr, "Firefly") => "Luciole",
        (Lang::It, "Firefly") => "Lucciola",
        (Lang::Pt, "Firefly") => "Vaga-lume",
        (Lang::Es, "pocket-ui covers only") => "Solo portadas pocket-ui",
        (Lang::Fr, "pocket-ui covers only") => "Jaquettes pocket-ui seules",
        (Lang::It, "pocket-ui covers only") => "Solo copertine pocket-ui",
        (Lang::Pt, "pocket-ui covers only") => "Só capas do pocket-ui",
        (Lang::Es, "Ignore Imgs/ and use pocket-ui covers") => "Ignora Imgs/ y usa las portadas de pocket-ui",
        (Lang::Fr, "Ignore Imgs/ and use pocket-ui covers") => "Ignore Imgs/, utilise les jaquettes pocket-ui",
        (Lang::It, "Ignore Imgs/ and use pocket-ui covers") => "Ignora Imgs/ e usa le copertine di pocket-ui",
        (Lang::Pt, "Ignore Imgs/ and use pocket-ui covers") => "Ignora Imgs/ e usa as capas do pocket-ui",
        (Lang::Es, "Only covers in .pocket-mini/covers/ show") => "Solo muestra .pocket-mini/covers/",
        (Lang::Fr, "Only covers in .pocket-mini/covers/ show") => "Affiche seulement .pocket-mini/covers/",
        (Lang::It, "Only covers in .pocket-mini/covers/ show") => "Mostra solo .pocket-mini/covers/",
        (Lang::Pt, "Only covers in .pocket-mini/covers/ show") => "Mostra só .pocket-mini/covers/",
        (Lang::Es, "Two different saves") => "Dos partidas distintas",
        (Lang::Fr, "Two different saves") => "Deux sauvegardes différentes",
        (Lang::It, "Two different saves") => "Due salvataggi diversi",
        (Lang::Pt, "Two different saves") => "Dois jogos guardados diferentes",
        (Lang::Es, "with two different saves") => "con dos partidas distintas",
        (Lang::Fr, "with two different saves") => "avec deux sauvegardes différentes",
        (Lang::It, "with two different saves") => "con due salvataggi diversi",
        (Lang::Pt, "with two different saves") => "com dois jogos guardados diferentes",
        (Lang::Es, "Not synced. This Pocket can't choose. Check the saves in RomM.") => "Sin sincronizar. Este Pocket no puede elegir. Revisa las partidas en RomM.",
        (Lang::Fr, "Not synced. This Pocket can't choose. Check the saves in RomM.") => "Non synchronisé. Ce Pocket ne peut pas choisir. Vérifie les sauvegardes dans RomM.",
        (Lang::It, "Not synced. This Pocket can't choose. Check the saves in RomM.") => "Non sincronizzato. Questo Pocket non può scegliere. Controlla i salvataggi in RomM.",
        (Lang::Pt, "Not synced. This Pocket can't choose. Check the saves in RomM.") => "Não sincronizado. Este Pocket não pode escolher. Vê os jogos guardados no RomM.",
        _ => return onboarding(lang, s),
    })
}

/// The setup guide, Home and save choices share the same terms in all six languages.
fn onboarding(lang: Lang, s: &str) -> Option<&'static str> {
    let [de, es, fr, it, pt] = match s {
        "Try GB, GBC, GBA, NES, SNES or Mega Drive." => [
            "Für GB, GBC, GBA, NES, SNES und Mega Drive.",
            "Para GB, GBC, GBA, NES, SNES y Mega Drive.",
            "Pour GB, GBC, GBA, NES, SNES et Mega Drive.",
            "Per GB, GBC, GBA, NES, SNES e Mega Drive.",
            "Para GB, GBC, GBA, NES, SNES e Mega Drive.",
        ],
        "MENU pauses the built-in player. Mini keeps separate saves. Choose the system launcher to keep using your original save." => [
            "MENU pausiert den integrierten Player. Mini speichert separat. Für deinen bisherigen Spielstand starte das Spiel über das System.",
            "MENU pausa el emulador integrado. Mini guarda por separado. Usa el lanzador del sistema para seguir con tu partida original.",
            "MENU met l’émulateur intégré en pause. Mini enregistre à part. Pour reprendre ta partie d’origine, utilise le lanceur du système.",
            "MENU mette in pausa l’emulatore integrato. Mini salva a parte. Avvia il gioco dal sistema per usare il salvataggio originale.",
            "MENU pausa o emulador integrado. O mini guarda em separado. Usa o iniciador do sistema para continuar o jogo guardado original.",
        ],
        "Allium can start mini at power on. This stays off until you enable it in System & updates." => [
            "Allium kann mini beim Einschalten starten. Das aktivierst du unter System & Updates.",
            "Allium puede abrir mini al encender. Actívalo en Sistema y actualizaciones.",
            "Allium peut ouvrir mini au démarrage. Active cette option dans Système et mises à jour.",
            "Allium può aprire mini all’avvio. Attiva l’opzione in Sistema e aggiornamenti.",
            "O Allium pode abrir o mini ao ligar. Ativa a opção em Sistema e atualizações.",
        ],
        "Pixel Transparency is for GB, GBC and GBA" => [
            "Pixel-Transparenz für GB, GBC und GBA",
            "Transparencia píxel para GB, GBC y GBA",
            "Transparence pixel pour GB, GBC et GBA",
            "Trasparenza pixel per GB, GBC e GBA",
            "Transparência pixel para GB, GBC e GBA",
        ],
        "Server not found. Try its IP address" => [
            "Server nicht gefunden. Nimm die IP",
            "Servidor no encontrado. Prueba la IP",
            "Serveur introuvable. Essaie son IP",
            "Server non trovato. Prova il suo IP",
            "Servidor não encontrado. Tenta o IP",
        ],
        "Untrusted certificate. Check the clock" => [
            "Zertifikat ungültig. Prüf die Uhrzeit",
            "Certificado no fiable. Revisa la hora",
            "Certificat refusé. Vérifie l’heure",
            "Certificato non valido. Verifica l’ora",
            "Certificado inválido. Verifica a hora",
        ],
        "Strength" => ["Stärke", "Intensidad", "Intensité", "Intensità", "Intensidade"],
        "Subtle" => ["Dezent", "Sutil", "Subtil", "Leggero", "Suave"],
        "Authentic" => ["Authentisch", "Auténtico", "Authentique", "Autentico", "Autêntico"],
        "Strong" => ["Stark", "Fuerte", "Fort", "Forte", "Forte"],
        "Press A to pick a game" => ["Mit A ein Spiel auswählen", "Pulsa A para elegir un juego", "Appuie sur A pour choisir un jeu", "Premi A per scegliere un gioco", "Prime A para escolher um jogo"],
        "How games play" => ["So laufen deine Spiele", "Cómo jugar", "Comment jouer", "Come giocare", "Como jogar"],
        "Built-in player" => ["Integrierter Player", "Emulador integrado", "Émulateur intégré", "Emulatore integrato", "Emulador integrado"],
        "On (beta)" => ["An (Beta)", "Sí (beta)", "Oui (bêta)", "Sì (beta)", "Sim (beta)"],
        "System & updates" => ["System & Updates", "Sistema y actualizaciones", "Système et mises à jour", "Sistema e aggiornamenti", "Sistema e atualizações"],
        "No games found yet" => ["Noch keine Spiele", "Aún no hay juegos", "Aucun jeu trouvé", "Nessun gioco", "Ainda não há jogos"],
        "Put games in Roms/<SYSTEM>/ on the card, e.g. Roms/GBA/" => [
            "Lege Spiele in Roms/<SYSTEM>/ ab, z. B. Roms/GBA/",
            "Pon los juegos en Roms/<SYSTEM>/, p. ej. Roms/GBA/",
            "Mets tes jeux dans Roms/<SYSTEM>/, ex. Roms/GBA/",
            "Metti i giochi in Roms/<SYSTEM>/, ad es. Roms/GBA/",
            "Põe os jogos em Roms/<SYSTEM>/, por ex. Roms/GBA/",
        ],
        "A game picked for you" => ["Ein Spiel für dich", "Un juego para ti", "Un jeu pour toi", "Un gioco per te", "Um jogo para ti"],
        "Pick a game" => ["Spiel wählen", "Elegir juego", "Choisir", "Scegli", "Escolher"],
        "Another" => ["Ein anderes", "Otro", "Un autre", "Un altro", "Outro"],
        "Scenes" => ["Szenen", "Escenas", "Scènes", "Scene", "Cenas"],
        "No mini scenes yet" => ["Noch keine mini-Szenen", "Aún no hay escenas de mini", "Pas encore de scène mini", "Nessuna scena di mini", "Ainda não há cenas do mini"],
        "Old mini scene and shared slots" => [
            "Alte mini-Szene und geteilte Slots",
            "Escena antigua y ranuras compartidas",
            "Ancienne scène et emplacements partagés",
            "Vecchia scena e slot condivisi",
            "Cena antiga e espaços partilhados",
        ],
        "Mini cannot load this old scene" => [
            "Mini kann diese alte Szene nicht laden",
            "Mini no puede cargar esta escena antigua",
            "Mini ne peut pas charger cette scène",
            "Mini non può caricare la vecchia scena",
            "O mini não pode carregar esta cena",
        ],
        "Shared slots found" => ["Geteilte Slots gefunden", "Ranuras compartidas encontradas", "Emplacements partagés trouvés", "Slot condivisi trovati", "Espaços partilhados encontrados"],
        "Shared save found" => ["Gemeinsamer Spielstand gefunden", "Partida compartida encontrada", "Sauvegarde partagée trouvée", "Salvataggio condiviso trovato", "Jogo guardado partilhado encontrado"],
        "A  Copy battery save & play" => [
            "A  Kopieren und spielen",
            "A  Copiar partida y jugar",
            "A  Copier et jouer",
            "A  Copia salvataggio e gioca",
            "A  Copiar e jogar",
        ],
        "Separate copy. Original stays." => [
            "Separate Kopie. Original bleibt.",
            "Copia aparte. Se conserva el original.",
            "Copie à part. Original conservé.",
            "Copia separata. L’originale resta.",
            "Cópia separada. O original fica intacto.",
        ],
        "Y  Start fresh in mini" => ["Y  In mini neu anfangen", "Y  Empezar de cero en mini", "Y  Recommencer dans mini", "Y  Ricomincia in mini", "Y  Começar de novo no mini"],
        "Other core's save stays untouched" => [
            "Der andere Spielstand bleibt erhalten",
            "Se conserva la partida del otro núcleo",
            "Sauvegarde de l’autre cœur conservée",
            "Resta il salvataggio dell’altro core",
            "O jogo do outro núcleo fica intacto",
        ],
        "Card save and old scene stay" => [
            "Spielstand und alte Szene bleiben",
            "Se conservan la partida y la escena",
            "Sauvegarde et scène conservées",
            "Restano il salvataggio e la scena",
            "O jogo e a cena ficam no cartão",
        ],
        "Your old states stay on the card" => [
            "Alte Spielstände bleiben auf der Karte",
            "Los estados quedan en la tarjeta",
            "Les anciens états restent sur la carte",
            "Gli stati restano sulla scheda",
            "Os estados ficam no cartão",
        ],
        "X  Play with System Launcher" => ["X  Über das System spielen", "X  Jugar desde el sistema", "X  Jouer via le système", "X  Avvia dal sistema", "X  Jogar pelo sistema"],
        "Check your slots there" => ["Dort findest du deine Slots", "Comprueba allí tus ranuras", "Vérifie tes emplacements là-bas", "Controlla lì i tuoi slot", "Verifica lá os teus espaços"],
        "The old scene stays on the card" => [
            "Die alte Szene bleibt auf der Karte",
            "La escena queda en la tarjeta",
            "L’ancienne scène reste sur la carte",
            "La vecchia scena resta sulla scheda",
            "A cena fica no cartão",
        ],
        "Use the launcher's own save" => [
            "Spielstand des Systems verwenden",
            "Usar la partida del lanzador",
            "Utiliser la sauvegarde du lanceur",
            "Usa il salvataggio del sistema",
            "Usar o jogo guardado pelo sistema",
        ],
        _ => return None,
    };
    Some(match lang {
        Lang::De => de,
        Lang::Es => es,
        Lang::Fr => fr,
        Lang::It => it,
        Lang::Pt => pt,
        _ => return None,
    })
}

fn german(s: &str) -> Option<&'static str> {
    Some(match s {
        "Save kept as is, not written" => "Spielstand bleibt, wird nicht geschrieben",
        "Allium's list" => "Alliums Liste",
        "Open" => "Öffnen",
        "Recent" => "Zuletzt",
        "Favourites" => "Favoriten",
        "Nothing here yet" => "Hier ist noch nichts",
        "Star a game with Y to put it on Favourites" => "Mit Y ein Spiel markieren, dann steht es hier",
        "Play a game and it waits here for you" => "Spiel etwas, dann wartet es hier auf dich",
        "Card" => "Karte",
        "Star" => "Merken",
        "Unstar" => "Vergessen",
        "Jump" => "Springen",
        "Back" => "Zurück",
        "Play" => "Spielen",
        "Turn" => "Umdrehen",
        "Front" => "Vorne",
        "Not played yet" => "Noch nicht gespielt",
        "Favourite" => "Favorit",
        "Continue" => "Weiterspielen",
        "Where you left off" => "Hier hast du aufgehört",
        "Settings" => "Einstellungen",
        "Language" => "Sprache",
        "Sounds" => "Töne",
        "Shelf space" => "Regalplatz",
        "Sealed new games" => "Neue Spiele eingeschweißt",
        "On" => "An",
        "Off" => "Aus",
        "Automatic" => "Automatisch",
        "Crate" => "Kiste",
        "The crate is empty" => "Die Kiste ist leer",
        "Every game stands on the shelf" => "Alle Spiele stehen im Regal",
        "Into the crate" => "In die Kiste",
        "Onto the shelf" => "Ins Regal",
        "Change" => "Ändern",
        "Stickers" => "Sticker",
        "Put on" => "Aufkleben",
        "Take off" => "Abziehen",
        "Done" => "Fertig",
        "Completed" => "Durchgespielt",
        "100 %" => "100 %",
        "Playing now" => "Spiele ich gerade",
        "Game of the year" => "Spiel des Jahres",
        "New" => "Neu",
        "In its film until its first start" => "In Folie bis zum ersten Start",
        "Recent games on the shelf, the rest in the crate" => "Zuletzt Gespieltes im Regal, Rest in der Kiste",
        "Every game on the shelf" => "Alle Spiele im Regal",
        "Soft sounds for the cases and the menus" => "Leise Töne für Hüllen und Menüs",
        "Played on this device" => "Auf diesem Gerät gespielt",
        "Allium's star" => "Alliums Stern",
        "Saved game" => "Spielstand",
        "Has a saved game" => "Hat einen Spielstand",
        "Updates" => "Updates",
        "Test channel:" => "Testkanal:",
        "Wi-Fi & SSH (Allium)" => "WLAN & SSH (Allium)",
        "Allium menu & SSH" => "Allium-Menü & SSH",
        "Allium's list with its Wi-Fi, SSH and settings" => "Alliums Liste mit WLAN, SSH und Einstellungen",
        "Allium's list with SSH and its own settings" => "Alliums Liste mit SSH und eigenen Einstellungen",
        "Not on the card" => "Nicht auf der Karte",
        "Cancel" => "Abbrechen",
        "Allium's own list and settings" => "Alliums eigene Liste und Einstellungen",
        "Letters" => "Schrift",
        "Retro pixel letters or Barlow" => "Retro-Pixelschrift oder Barlow",
        "Colours" => "Farben",
        "Cocoa" => "Kakao",
        "Olive" => "Oliv",
        "Light" => "Hell",
        "Firefly" => "Glühwürmchen",
        "Box art" => "Cover",
        "Waits for Wi-Fi" => "Wartet auf WLAN",
        "Covers for games without one, when Wi-Fi is on" => "Cover für Spiele ohne, wenn WLAN an ist",
        "Your own pictures in Imgs/ always show" => "Eigene Bilder in Imgs/ zeigt es immer",
        "Only covers in .pocket-mini/covers/ show" => "Zeigt nur Cover aus .pocket-mini/covers/",
        "pocket-ui covers only" => "Nur pocket-ui-Cover",
        "Ignore Imgs/ and use pocket-ui covers" => "Zeigt pocket-ui-Cover statt der Bilder in Imgs/",
        "Getting covers from libretro" => "Lade Cover von libretro",
        "New covers:" => "Neue Cover:",
        "none found:" => "keins gefunden:",
        "The cover server didn't answer. It tries again later" => "Der Cover-Server antwortet nicht. Später nochmal",
        "Put the update file in the card's top folder" => "Die Update-Datei in den obersten Ordner der Karte legen",
        "As a file in the card's top folder" => "Als Datei im obersten Ordner der Karte",
        "Look now" => "Jetzt nachsehen",
        "Up to date" => "Aktuell",
        "Looking…" => "Sehe nach …",
        "Install" => "Installieren:",
        "Installing…" => "Installiere …",
        "Installing" => "Installiere",
        "Starting…" => "Startet neu …",
        "Try again" => "Nochmal",
        "No Wi-Fi" => "Kein WLAN",
        "Version" => "Version",
        "Update" => "Update",
        "Update available:" => "Update verfügbar:",
        "This is the newest" => "Das ist die neueste",
        "Over Wi-Fi, or as a file on the card" => "Über WLAN oder als Datei auf der Karte",
        "Turn Wi-Fi on in Allium's list (MENU), or put the update file on the card" => "WLAN in Alliums Liste (MENU) einschalten oder die Update-Datei auf die Karte legen",
        "didn't start, so it was taken back" => "startete nicht und wurde zurückgenommen",
        "The update list isn't signed by us. Nothing was changed." => "Die Update-Liste ist nicht von uns signiert. Nichts wurde geändert.",
        "Couldn't reach the update server. Check Wi-Fi." => "Update-Server nicht erreichbar. WLAN prüfen.",
        "No saved game yet" => "Noch kein Spielstand",
        "Picture of your last saved state" => "Bild vom letzten Speicherstand",
        "Settings: START" => "Einstellungen: START",
        "Stars from Allium came along" => "Sterne aus Allium übernommen",
        "Home screen" => "Startbildschirm",
        "At power on and after every game. MENU, then Exit to Allium" => "Beim Einschalten und nach jedem Spiel. MENU, dann Zu Allium",
        "Allium's list at power on. pocket-ui mini is in Apps" => "Beim Einschalten Alliums Liste. pocket-ui mini ist in Apps",
        "Not switched" => "Nicht umgestellt",
        "Guest" => "Gast",
        "Spines and covers from ScreenScraper, when Wi-Fi is on" => "Buchrücken und Cover von ScreenScraper, wenn WLAN an ist",
        "Getting spines from ScreenScraper" => "Lade Buchrücken von ScreenScraper",
        "New spines and covers:" => "Neue Buchrücken und Cover:",
        "Your account: .pocket-mini/screenscraper.json" => "Dein Konto: .pocket-mini/screenscraper.json",
        "Just Play" => "Losspielen",
        "Wi-Fi" => "WLAN",
        "Connected. Off powers the Wi-Fi chip down" => "Verbunden. Aus schaltet den WLAN-Chip stromlos",
        "Connecting, this takes a few seconds" => "Verbindet, das dauert ein paar Sekunden",
        "Off: the chip is powered down, nothing goes online" => "Aus: der Chip ist stromlos, nichts geht online",
        "set up Wi-Fi in Allium first" => "erst WLAN in Allium einrichten",
        "Allium's wifi.json is not readable" => "Alliums wifi.json ist nicht lesbar",
        "Allium is not on the card" => "Allium ist nicht auf der Karte",
        "Not set up" => "Nicht eingerichtet",
        "Reading" => "Liest",
        "Not reached" => "Nicht erreicht",
        "Your server and token in .pocket-mini/romm.json" => "Server und Token in .pocket-mini/romm.json",
        "Saves and games from your RomM server, when Wi-Fi is on" => "Spielstände und Spiele von deinem RomM-Server, wenn WLAN an ist",
        "Reading your RomM server" => "Lese deinen RomM-Server",
        "Save sync off" => "Spielstand-Abgleich aus",
        "Not on the card:" => "Nicht auf der Karte:",
        "Save sync" => "Spielstände abgleichen",
        "Every game of your server for this card is on it" => "Alle Spiele deines Servers für diese Karte sind drauf",
        "Turn on Wi-Fi to see your RomM games" => "WLAN einschalten, um deine RomM-Spiele zu sehen",
        "Stop" => "Stopp",
        "Download" => "Laden",
        "up" => "hoch",
        "down" => "runter",
        "played apart, both kept" => "getrennt gespielt, beide behalten",
        "next time" => "beim nächsten Mal",
        "Saves in step with RomM" => "Spielstände wie auf RomM",
        "Two different saves" => "Zwei verschiedene Spielstände",
        "with two different saves" => "mit zwei verschiedenen Spielständen",
        "Not synced. This Pocket can't choose. Check the saves in RomM." => "Nicht abgeglichen. Dieses Pocket kann nicht wählen. Sieh dir die Spielstände in RomM an.",
        "Saves" => "Spielstände",
        "Can't reach your RomM server" => "Dein RomM-Server ist nicht erreichbar",
        "RomM did not take the sign-in in romm.json" => "RomM nimmt die Anmeldung aus romm.json nicht an",
        "That address is not a RomM server" => "Diese Adresse ist kein RomM-Server",
        "Not enough free space on the card" => "Nicht genug Platz auf der Karte",
        "Stopped. A goes on from there" => "Gestoppt. A macht dort weiter",
        "It came out the wrong size. A tries again" => "Falsche Größe angekommen. A versucht es nochmal",
        "Can't write to the card" => "Kann nicht auf die Karte schreiben",
        "RomM doesn't have it any more" => "RomM hat es nicht mehr",
        "RomM answered with an error" => "RomM meldet einen Fehler",
        "Text size" => "Textgröße",
        "Larger letters on every page" => "Größere Schrift auf jeder Seite",
        "Normal" => "Normal",
        "Large" => "Groß",
        "Brightness" => "Helligkeit",
        "Clock" => "Uhr",
        "Sleep after" => "Ruhezustand nach",
        "Look" => "Aussehen",
        "Games" => "Spiele",
        "System" => "System",
        "About" => "Über",
        "Not here" => "Nicht vorhanden",
        "This handheld has no light to set here" => "Hier lässt sich die Helligkeit nicht einstellen",
        "MENU with Up and Down sets it too, in every game" => "MENU mit Hoch und Runter stellt sie auch ein, in jedem Spiel",
        "Set up Wi-Fi in Allium first" => "Zuerst WLAN in Allium einrichten",
        "Set over Wi-Fi at every start. Now" => "Wird bei jedem Start über WLAN gestellt. Jetzt",
        "Off: the clock keeps its own time. Now" => "Aus: die Uhr behält ihre eigene Zeit. Jetzt",
        "With no button pressed, from the next start" => "Ohne Tastendruck, ab dem nächsten Start",
        "Free on the card:" => "Frei auf der Karte:",
        "Memory in use:" => "Speicher belegt:",
        "Search" => "Suche",
        "Not completed" => "Nicht durchgespielt",
        "Read" => "Lesen",
        "Your notes" => "Deine Notizen",
        "File" => "Datei",
        "The rest is too long to show here" => "Der Rest ist zu lang für diese Seite",
        "Scroll" => "Blättern",
        "Page" => "Seite",
        "Next file" => "Nächste Datei",
        "All systems" => "Alle Systeme",
        "Type a few letters of a game's name" => "Ein paar Buchstaben eines Spielnamens tippen",
        "No game has" => "Kein Spiel enthält",
        "Type" => "Tippen",
        "Find a game" => "Ein Spiel finden",
        "A few letters, then A to play" => "Ein paar Buchstaben, dann A zum Spielen",
        "Delete" => "Löschen",
        "To the games" => "Zu den Spielen",
        "OnionOS's menu" => "OnionOS-Menü",
        "OnionOS's own menu and settings" => "Das eigene Menü und die Einstellungen von OnionOS",
        "Turn Wi-Fi on in OnionOS's menu, or put the update file on the card" => "WLAN im OnionOS-Menü einschalten oder die Update-Datei auf die Karte legen",
        "Not readable" => "Nicht lesbar",
        "Lived-in shelf" => "Lebendiges Regal",
        "Companion" => "Begleiter",
        "Cat" => "Katze",
        "Maltese" => "Malteser",
        "Naps on the shelf where there is room" => "Schläft im Regal, wo Platz ist",
        "Cases lean a little, with uneven spaces" => "Hüllen lehnen leicht, mit lockeren Abständen",
        "Console looks" => "Konsolen-Aussehen",
        "Hardware colours, models and regional names" => "Gehäusefarben, Modelle und regionale Namen",
        "Details" => "Details",
        "Filter" => "Filter",
        "All" => "Alle",
        "Unplayed" => "Ungespielt",
        "No favourite games on this shelf yet" => "Noch keine Favoriten in diesem Regal",
        "No completed games on this shelf yet" => "Noch keine durchgespielten Spiele in diesem Regal",
        "Every game on this shelf has been played" => "Alle Spiele in diesem Regal wurden schon gespielt",
        "Maker" => "Hersteller",
        "Released" => "Erschienen",
        "Media" => "Medium",
        "Default" => "Standard",
        "Custom" => "Angepasst",
        "Next console" => "Nächste Konsole",
        "Console" => "Konsole",
        "Original" => "Original",
        "Scan, connect and manage Wi-Fi networks" => "Netze suchen, verbinden und verwalten",
        "Pocket Sync" => "Pocket Sync",
        "Saves in step with your other pocket-ui handheld" => "Spielstände wie auf deinem anderen Handheld",
        "Update needed" => "Update nötig",
        "Update pocket-ui on both handhelds to sync." => "Aktualisiere pocket-ui auf beiden Handhelds zum Abgleichen.",
        "Pair again to sync with this handheld." => "Kopple neu, um mit diesem Handheld abzugleichen.",
        "Connected" => "Verbunden",
        "Not connected" => "Nicht verbunden",
        "Scanning…" => "Suche Netze …",
        "Connecting…" => "Verbinde …",
        "Turning Wi-Fi on…" => "Schalte WLAN ein …",
        "Turning Wi-Fi off…" => "Schalte WLAN aus …",
        "Forgetting…" => "Vergesse …",
        "Saved" => "Gespeichert",
        "Out of range" => "Außer Reichweite",
        "No password" => "Offen",
        "Join hidden network…" => "Verstecktes Netz verbinden …",
        "Switching network…" => "Wechsle Netz …",
        "Waiting for IP…" => "Warte auf IP-Adresse …",
        "No networks found. Try 2.4 GHz and WPA2." => "Keine Netze gefunden. Versuche 2,4 GHz und WPA2.",
        "Wi-Fi is off. Press A to turn it on and scan for networks." => "WLAN ist aus. A schaltet es ein und sucht nach Netzen.",
        "Connect" => "Verbinden",
        "Forget" => "Vergessen",
        "Scan" => "Suchen",
        "Turn on" => "Einschalten",
        "Turn off" => "Ausschalten",
        "Password for" => "Passwort für",
        "Hidden network" => "Verstecktes Netz",
        "Enter the network password" => "Bitte das WLAN-Passwort eingeben",
        "Enter the network name" => "Bitte den Netzwerknamen eingeben",
        "Leave empty for an open network" => "Leer lassen für ein offenes Netz",
        "Show" => "Zeigen",
        "Hide" => "Verbergen",
        "Shift" => "Groß",
        "Symbols" => "Symbole",
        "Clear" => "Leeren",
        "Next" => "Weiter",
        "Space" => "Leer",
        "Look & sound" => "Aussehen & Ton",
        "Colours, fonts, text size, brightness, sounds" => "Farben, Schrift, Textgröße, Helligkeit, Töne",
        "Games & player" => "Spiele & Player",
        "Built-in player, looks, box art, RomM" => "Integrierter Player, Looks, Cover, RomM",
        "Connections" => "Verbindungen",
        "Wi-Fi, SSH, file transfer, clock" => "WLAN, SSH, Dateiübertragung, Uhr",
        "Wi-Fi networks" => "WLAN-Netze",
        "Sleep, startup, updates, storage" => "Ruhezustand, Start, Updates, Speicher",
        "Plays games here, with a pause menu on MENU" => "Spielt hier, mit Pausenmenü auf MENU",
        "Default picture" => "Standard-Bildformat",
        "Aspect, integer or full screen" => "Original, ganzzahlig oder Vollbild",
        "Aspect" => "Original",
        "Integer" => "Ganzzahlig",
        "Full" => "Vollbild",
        "Default look" => "Standard-Look",
        "Clean" => "Klar",
        "Sharp" => "Scharf",
        "LCD" => "LCD",
        "LCD + GBA" => "LCD + GBA",
        "Pixel Transparency" => "Pixel-Transparenz",
        "Scanlines" => "Scanlines",
        "Micro-Rewind" => "Micro-Rewind",
        "Hold MENU + L2 to rewind" => "MENU + L2 halten zum Zurückspulen",
        "Auto-resume" => "Auto-Fortsetzen",
        "Pick up where you left off" => "Direkt weiterspielen beim Start",
        "SSH" => "SSH",
        "Remote shell access over Wi-Fi" => "SSH-Zugang über WLAN",
        "Web file browser" => "Web-Dateibrowser",
        "Browse and copy card files from a web browser" => "Karten-Dateien direkt im Browser verwalten",
        "FTP" => "FTP",
        "Transfer games and saves over FTP" => "Spiele und Spielstände per FTP übertragen",
        "Start at power on" => "Beim Einschalten starten",
        "System & storage" => "System & Speicher",
        "Card space, battery, Wi-Fi IP, version and log path" => "Speicherplatz, Akku, WLAN-IP, Version und Log-Pfad",
        "Allium menu" => "Allium-Menü",
        "About pocket-ui mini" => "Über pocket-ui mini",
        "Storage" => "Speicher",
        "free" => "frei",
        "of" => "von",
        "Battery" => "Akku",
        "Charging" => "Lädt",
        "Memory" => "Arbeitsspeicher",
        "Log" => "Protokoll",
        "Unknown" => "Unbekannt",
        "ScreenScraper" => "ScreenScraper",
        "RomM" => "RomM",
        "Quick" => "Schnell",
        "Quick settings" => "Schnellmenü",
        "Just Play picks" => "Just Play wählt",
        "Playing now and favourites first, or pure chance" => "„Spiele ich gerade“ und Favoriten oder Zufall",
        "Pure chance" => "Reiner Zufall",
        "Smart" => "Mit Gespür",
        "You are playing this one now" => "Das spielst du gerade",
        "A favourite you have not started yet" => "Ein Favorit, noch nicht angefangen",
        "Started, not completed yet" => "Angefangen, noch nicht durch",
        "Completed. Time for another round?" => "Schon durchgespielt. Noch eine Runde?",
        "Picked by pure chance" => "Reiner Zufall",
        "Saves & check" => "Spielstände & Prüfung",
        "Export a copy" => "Kopie exportieren",
        "Restore a copy" => "Kopie zurückholen",
        "Game check" => "Spiel prüfen",
        "Copy saved:" => "Kopie gesichert:",
        "No copies yet. Export one first" => "Noch keine Kopie. Erst eine exportieren",
        "This copy cannot be restored:" => "Diese Kopie kann nicht zurück:",
        "Restored. The copy before it is in Save Exports" => "Zurückgeholt. Der Stand davor liegt in Save Exports",
        "Save path unclear:" => "Speicherort unklar:",
        "Battery save:" => "Spielstand:",
        "No battery save yet" => "Noch kein Spielstand",
        "Clock file (RTC):" => "Uhr-Datei (RTC):",
        "No clock file (RTC)" => "Keine Uhr-Datei (RTC)",
        "First copy, before the player saved" => "Erste Kopie, bevor der Player speicherte",
        "Copy from the last player session" => "Kopie aus der letzten Player-Runde",
        "Extra copy kept by the player" => "Zusätzliche Kopie des Players",
        "Your save before a RomM download" => "Dein Stand vor einem RomM-Download",
        "Last save from RomM" => "Letzter Stand von RomM",
        "more copies" => "weitere Kopien",
        "RetroArch keeps its own resume point for this game" => "RetroArch hat für dieses Spiel einen eigenen Fortsetzpunkt",
        "Copies in Save Exports:" => "Kopien in Save Exports:",
        "Choose" => "Wählen",
        "no clock file" => "ohne Uhr-Datei",
        "with clock file" => "mit Uhr-Datei",
        "Before restore" => "Vor dem Zurückholen",
        "A again replaces the save. The current one is kept as a copy first" => "Noch einmal A ersetzt den Stand. Der jetzige wird vorher kopiert",
        "RetroArch's own resume point may load over it in RetroArch" => "RetroArchs eigener Fortsetzpunkt kann ihn in RetroArch überdecken",
        "Restore now" => "Jetzt zurückholen",
        "Restore" => "Zurückholen",
        "Last start:" => "Letzter Start:",
        "Nothing to check" => "Nichts zu prüfen",
        "Check again" => "Nochmal prüfen",
        "No battery save for this game yet" => "Für dieses Spiel gibt es noch keinen Spielstand",
        "RomM is working. Try again when it is done" => "RomM arbeitet gerade. Danach nochmal versuchen",
        "A game is running. Try again after it" => "Ein Spiel läuft. Danach nochmal versuchen",
        "The copy belongs to another game" => "Die Kopie gehört zu einem anderen Spiel",
        "The copy was made with another core" => "Die Kopie stammt von einem anderen Core",
        "The game file is too large to check. Copy the files by hand" => "Die Spieldatei ist zu groß zum Prüfen. Dateien bitte von Hand kopieren",
        "The game file changed since the copy was made" => "Die Spieldatei hat sich seit der Kopie geändert",
        "Not enough room on the card" => "Zu wenig Platz auf der Karte",
        "Not one of this game's copies" => "Keine Kopie dieses Spiels",
        "Core found" => "Core gefunden",
        "The core file is missing" => "Die Core-Datei fehlt",
        "No RetroArch core for it here: the system starts it its own way" => "Kein RetroArch-Core dafür: das System startet es selbst",
        "Nothing missing found" => "Nichts fehlt",
        "The game file is missing" => "Die Spieldatei fehlt",
        "The game is not a file" => "Das Spiel ist keine Datei",
        "The game file is empty" => "Die Spieldatei ist leer",
        "The zip holds a game" => "Das Zip enthält ein Spiel",
        "The zip holds no game it can start" => "Das Zip enthält kein startbares Spiel",
        "The game file is there" => "Die Spieldatei ist da",
        "A BIOS file is empty" => "Eine BIOS-Datei ist leer",
        "A BIOS file has the wrong size" => "Eine BIOS-Datei hat die falsche Größe",
        "BIOS checked" => "BIOS geprüft",
        "BIOS of a version this check does not know (not checked)" => "BIOS in einer unbekannten Fassung (ungeprüft)",
        "BIOS there" => "BIOS vorhanden",
        "No BIOS: the core uses its own, most games start" => "Kein BIOS: der Core nimmt sein eigenes, die meisten Spiele starten",
        "A BIOS file is missing (one of these)" => "Eine BIOS-Datei fehlt (eine davon)",
        "A BIOS file is missing" => "Eine BIOS-Datei fehlt",
        "A required BIOS file is missing" => "Eine nötige BIOS-Datei fehlt",
        "The list is long: only its start was checked" => "Die Liste ist lang: nur ihr Anfang wurde geprüft",
        "Empty track" => "Leerer Track",
        "Missing track" => "Fehlender Track",
        "Empty disc" => "Leere Disc",
        "Missing disc" => "Fehlende Disc",
        "A track lies outside the game's folder" => "Ein Track liegt außerhalb des Spielordners",
        "Every track is there" => "Alle Tracks sind da",
        "The cue sheet does not read" => "Die CUE-Datei ist nicht lesbar",
        "The cue sheet names no track file" => "Die CUE-Datei nennt keine Track-Datei",
        "More tracks than this check reads" => "Mehr Tracks, als die Prüfung liest",
        "The playlist does not read" => "Die Playlist ist nicht lesbar",
        "The playlist names no disc" => "Die Playlist nennt keine Disc",
        "More discs than this check reads" => "Mehr Discs, als die Prüfung liest",
        "A disc lies outside the game's folder" => "Eine Disc liegt außerhalb des Spielordners",
        "A playlist inside the playlist (not checked)" => "Eine Playlist in der Playlist (ungeprüft)",
        "Every disc is there" => "Alle Discs sind da",
        "The core could not be loaded" => "Der Core ließ sich nicht laden",
        "This core needs graphics the built-in player does not have" => "Dieser Core braucht Grafik, die der eingebaute Player nicht hat",
        "The game file could not be read" => "Die Spieldatei war nicht lesbar",
        "The core refused the game file" => "Der Core hat die Spieldatei abgelehnt",
        "The core stopped while loading" => "Der Core ist beim Laden abgestürzt",
        "Another game was still running" => "Ein anderes Spiel lief noch",
        "Its save folder is unclear" => "Sein Speicherordner ist unklar",
        "Check" => "Prüfen",
        "Update available" => "Update verfügbar",
        "Current:" => "Aktuell:",
        "New:" => "Neu:",
        "Download:" => "Download:",
        "Games and settings stay safe" => "Spiele und Einstellungen bleiben erhalten",
        "Install now" => "Jetzt installieren",
        "Restart" => "Neu starten",
        "Restart? Press A" => "Neu starten? A drücken",
        "Replace? Press A" => "Überschreiben? A drücken",
        "Guide" => "Anleitung",
        "In game:" => "Im Spiel:",
        "Rewind" => "Rewind",
        "Fast-forward" => "Vorspulen",
        "RomM is not set up yet" => "RomM ist noch nicht eingerichtet",
        "Create this file on your SD card:" => "Lege diese Datei auf deiner SD-Karte an:",
        "Or use user and password, then open RomM with Wi-Fi on." => "Oder nutze user und password und öffne RomM mit WLAN.",
        "Setup guide" => "Einrichtung",
        "Exit to OnionOS" => "Zu OnionOS",
        "Exit to Allium" => "Zu Allium",
        "Launch with system" => "Mit dem System starten",
        "Game could not start" => "Spiel ließ sich nicht starten",
        "Core stopped during launch" => "Der Core ist beim Start abgestürzt",
        "Save path unavailable" => "Speicherort nicht verfügbar",
        "This game did not start" => "Dieses Spiel ist nicht gestartet",
        "The Game check found nothing missing on the card" => "Die Spielprüfung fand auf der Karte nichts Fehlendes",
        "The system's own launcher can try it: A" => "Der Starter des Systems kann es versuchen: A",
        "The built-in player has a core for it: Settings, Games & player" => "Der eingebaute Player hat einen Core dafür: Einstellungen, Spiele & Player",
        "Allium could not start the game" => "Allium konnte das Spiel nicht starten",
        "Allium has no emulator set up for this game" => "Allium hat für dieses Spiel keinen Emulator eingerichtet",
        "OnionOS has no emulator set up for this game" => "OnionOS hat für dieses Spiel keinen Emulator eingerichtet",
        "OnionOS could not start the game" => "OnionOS konnte das Spiel nicht starten",
        "Game not found" => "Spiel nicht gefunden",
        "Selected core changed" => "Der gewählte Core hat sich geändert",
        "Welcome to pocket-ui mini" => "Willkommen bei pocket-ui mini",
        "A friend on the shelf" => "Ein Freund im Regal",
        "Pick a language and a look. You can change it all later in Settings." => "Wähle Sprache und Aussehen. In den Einstellungen lässt sich alles später ändern.",
        "A small companion naps on Home's shelf where there is room. Pick one, or Off." => "Ein kleiner Begleiter schläft im Regal auf Home, wo Platz ist. Such dir einen aus oder Aus.",
        "Battery, storage, Wi-Fi, light, clock and updates" => "Akku, Speicher, WLAN, Licht, Uhr und Updates",
        "Best for Game Boy, NES, SNES, Mega Drive" => "Ideal für Game Boy, NES, SNES, Mega Drive",
        _ => return onboarding(Lang::De, s),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn german_has_every_sentence_and_english_is_as_written() {
        let _l = i18n::for_this_thread(Lang::De);
        set(Lang::De);
        assert_eq!(t("Continue"), "Weiterspielen");
        assert_eq!(games(1), "1 Spiel");
        assert_eq!(games(3), "3 Spiele");
        set(Lang::En);
        assert_eq!(t("Continue"), "Continue");
        assert_eq!(games(3), "3 games");
    }

    /// Settings' sections and rows, Search, the reading page and the Completed stamp speak German too.
    #[test]
    fn the_new_pages_have_german() {
        for s in ["Text size", "Larger letters on every page", "Normal", "Large", "Brightness", "Clock", "Sleep after", "Look", "Games", "System", "About", "Not here", "This handheld has no light to set here", "MENU with Up and Down sets it too, in every game", "Set up Wi-Fi in Allium first", "Set over Wi-Fi at every start. Now", "Off: the clock keeps its own time. Now", "With no button pressed, from the next start", "Free on the card:", "Memory in use:", "Search", "Not completed", "Read", "Your notes", "File", "The rest is too long to show here", "Scroll", "Page", "Next file", "All systems", "Type a few letters of a game's name", "No game has", "Type", "Delete", "To the games", "OnionOS's menu", "OnionOS's own menu and settings", "Turn Wi-Fi on in OnionOS's menu, or put the update file on the card", "Not readable", "Find a game", "A few letters, then A to play", "Completed", "Not set up", "Version"] {
            assert!(german(s).is_some(), "{s}");
        }
        for row in crate::settings::rows(crate::settings::Has { wifi: true, screenscraper: true, home: true, onion: false, allium_services: true, host_menu: true, light: true }) {
            assert!(german(row.section().name()).is_some(), "{:?}", row.section());
            assert!(german(row.name(true)).is_some(), "missing DE for row {:?}", row);
        }
        for cat in crate::settings::categories(crate::settings::Has { wifi: true, screenscraper: true, home: true, onion: false, allium_services: true, host_menu: true, light: true }) {
            assert!(german(cat.name()).is_some(), "missing DE for category {:?}", cat);
            assert!(german(cat.about(crate::settings::Has { wifi: true, ..Default::default() })).is_some(), "missing DE for category about {:?}", cat);
        }
        for s in ["Check", "Update available", "Current:", "New:", "Download:", "Games and settings stay safe", "Install now", "Restart", "Restart? Press A", "Replace? Press A", "Guide", "In game:", "Rewind", "Fast-forward", "RomM is not set up yet", "Server not found. Try its IP address", "Untrusted certificate. Check the clock", "Create this file on your SD card:", "Or use user and password, then open RomM with Wi-Fi on."] {
            assert!(german(s).is_some(), "missing DE for {s}");
        }
    }

    /// The menu (MENU on Home), the Device page, the first-start guide and a failed start's page speak German too.
    #[test]
    fn the_menu_the_guide_and_the_start_help_have_german() {
        let _l = i18n::for_this_thread(Lang::De);
        set(Lang::De);
        let mut english: Vec<&str> = vec!["Back to the shelf", "Device", "Setup guide", "Exit to OnionOS", "Exit to Allium", "Menu", "Change", "Done", "Next", "Skip", "More", "Charging", "Not readable", "Battery", "Launch with system", "Games", "Game could not start", "Core stopped during launch", "Save path unavailable"];
        english.extend(["Setup guide", "Exit to OnionOS", "Exit to Allium", "Launch with system", "Game could not start", "Core stopped during launch", "Save path unavailable", "This game did not start", "The Game check found nothing missing on the card", "The system's own launcher can try it: A", "The built-in player has a core for it: Settings, Games & player", "Allium could not start the game", "Allium has no emulator set up for this game", "OnionOS has no emulator set up for this game", "OnionOS could not start the game", "Game not found", "Selected core changed", "Welcome to pocket-ui mini", "A friend on the shelf", "How games play", "Pick a language and a look. You can change it all later in Settings.", "A small companion naps on Home's shelf where there is room. Pick one, or Off.", "Battery, storage, Wi-Fi, light, clock and updates", "Best for Game Boy, NES, SNES, Mega Drive"]);
        for s in english {
            assert_ne!(t(s), s, "missing DE for {s}");
        }
        let has = crate::settings::Has { wifi: true, light: true, ..Default::default() };
        for row in crate::settings::device_rows(has) {
            assert!(german(row.name(true)).is_some() || i18n::tr(row.name(true)) != row.name(true), "missing DE for Device row {row:?}");
        }
        set(Lang::En);
    }

    #[test]
    fn onboarding_actions_and_help_are_localised() {
        for lang in CHOICES.into_iter().flatten() {
            let _l = i18n::for_this_thread(lang);
            for s in ["Press A to pick a game", "Another", "Scenes", "No mini scenes yet",
                      "Separate copy. Original stays.", "A  Copy battery save & play", "Y  Start fresh in mini",
                      "X  Play with System Launcher", "How games play", "Built-in player",
                      "Strength", "Subtle", "Authentic", "Strong"] {
                let shown = t(s);
                assert_eq!(shown == s, lang == Lang::En, "{lang:?}: {s}");
                if s.contains("  ") {
                    assert_eq!(shown.split_whitespace().next(), s.split_whitespace().next(), "{lang:?}: {s}");
                }
            }
            let help = t(crate::settings::Row::PlayerLook.about(false));
            assert!(help.contains(&t("Pixel Transparency")), "{lang:?}: {help}");
            for system in ["GB", "GBC", "GBA"] {
                assert!(help.split(|c: char| !c.is_alphabetic()).any(|word| word == system), "{lang:?}: {help}");
            }
        }
    }

    /// Settings > Colours > Firefly is named in every language the mini offers, never left in English.
    #[test]
    fn firefly_is_named_in_every_language() {
        let mut names = std::collections::HashSet::new();
        for lang in CHOICES.iter().flatten() {
            let _l = i18n::for_this_thread(*lang);
            set(*lang);
            let n = t(crate::settings::Colours::Firefly.name());
            assert!(*lang == Lang::En || n != "Firefly", "{lang:?}: {n}");
            names.insert(n);
        }
        set(Lang::En);
        assert_eq!(names.len(), CHOICES.iter().flatten().count());
    }

    #[test]
    fn alliums_locale_file_picks_the_language() {
        let d = std::env::temp_dir().join(format!("mini-words-{}", std::process::id()));
        std::fs::create_dir_all(d.join("state")).unwrap();
        assert_eq!(allium_lang(&d), Lang::En, "no file: English");
        std::fs::write(d.join("state/locale.json"), r#"{"lang":"de-DE"}"#).unwrap();
        assert_eq!(allium_lang(&d), Lang::De);
        std::fs::write(d.join("state/locale.json"), r#"{"lang":"ja-JP"}"#).unwrap();
        assert_eq!(allium_lang(&d), Lang::En, "a language the mini has no letters for: English");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The Latin fonts (`latin-fonts`, assets/fonts/latin/) lose nothing the mini can show: every letter of the
    /// translation tables of its languages, of its Settings and of the systems' names in each of them is in the cut
    /// face whenever the full face has it.
    #[test]
    fn the_latin_fonts_keep_every_letter_of_the_mini_s_languages() {
        let faces = [
            (&include_bytes!("../../assets/fonts/DepartureMono-Regular.otf")[..], &include_bytes!("../../assets/fonts/latin/DepartureMono-Regular.otf")[..]),
            (&include_bytes!("../../assets/fonts/BarlowCondensed-SemiBold.ttf")[..], &include_bytes!("../../assets/fonts/latin/BarlowCondensed-SemiBold.ttf")[..]),
            (&include_bytes!("../../assets/fonts/Barlow-Medium.ttf")[..], &include_bytes!("../../assets/fonts/latin/Barlow-Medium.ttf")[..]),
        ];
        let mut text = String::new();
        for code in ["de", "es", "fr", "it", "pt"] {
            let tsv = std::fs::read_to_string(format!("{}/../assets/i18n/{code}.tsv", env!("CARGO_MANIFEST_DIR"))).unwrap();
            assert!(tsv.lines().count() > 1000, "{code}.tsv read");
            text.push_str(&tsv);
        }
        for lang in CHOICES.iter().flatten() {
            let _l = i18n::for_this_thread(*lang);
            set(*lang);
            for wifi in [true, false] {
                for row in crate::settings::rows(crate::settings::Has { wifi, screenscraper: true, home: true, onion: false, allium_services: wifi, host_menu: true, light: true }) {
                    text.push_str(&t(row.name(wifi)));
                    text.push_str(&t(row.about(wifi)));
                }
                for cat in crate::settings::categories(crate::settings::Has { wifi, screenscraper: true, home: true, onion: false, allium_services: wifi, host_menu: true, light: true }) {
                    text.push_str(&t(cat.name()));
                    text.push_str(&t(cat.about(crate::settings::Has { wifi, ..Default::default() })));
                }
            }
            for c in crate::settings::Colours::ALL {
                text.push_str(&t(c.name()));
            }
            for (_, id, _) in crate::library::SYSTEMS {
                text.push_str(&crate::library::full_name(id));
            }
            text.push_str(&choice_name(None, *lang));
            text.push_str(&games(3));
            text.push_str(&free_places(2));
            text.push_str(&room_for(20));
        }
        set(Lang::En);
        let chars: std::collections::BTreeSet<char> = text.chars().filter(|c| !c.is_control() && !c.is_whitespace() && *c != '\u{200b}').collect();
        for (full, latin) in faces {
            let (full, latin) = (fontdue::Font::from_bytes(full, Default::default()).unwrap(), fontdue::Font::from_bytes(latin, Default::default()).unwrap());
            let lost: String = chars.iter().filter(|c| full.lookup_glyph_index(**c) != 0 && latin.lookup_glyph_index(**c) == 0).collect();
            assert!(lost.is_empty(), "letters the cut face lost: {lost}");
            assert!(latin.glyph_count() * 2 < full.glyph_count() || full.glyph_count() < 800, "the cut face is smaller");
        }
    }
}
