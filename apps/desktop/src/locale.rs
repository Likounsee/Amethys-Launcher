//! Launcher locale: one user choice combining language, country and currency.
//!
//! The user picks a single entry such as « Français (France) — EUR ». The
//! language drives the interface, the country/currency drive price display.
//! Nothing here converts currencies: a price is always shown in the currency
//! it was published in, formatted with the conventions of the chosen locale.

/// One selectable locale entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocaleOption {
    /// BCP-47 tag persisted in the settings file (`fr-FR`, `en-US`…).
    pub tag: &'static str,
    /// Label shown in the selector, in the locale's own language.
    pub label: &'static str,
    /// ISO-4217 currency used by this country.
    pub currency: &'static str,
    /// `59,99` (true) or `59.99` (false).
    pub decimal_comma: bool,
    /// `$59.99` (true) or `59,99 €` (false).
    pub symbol_first: bool,
}

const fn opt(
    tag: &'static str,
    label: &'static str,
    currency: &'static str,
    decimal_comma: bool,
    symbol_first: bool,
) -> LocaleOption {
    LocaleOption {
        tag,
        label,
        currency,
        decimal_comma,
        symbol_first,
    }
}

/// Supported locales. Index 0 is the default.
pub const LOCALES: [LocaleOption; 13] = [
    opt("fr-FR", "Français (France)", "EUR", true, false),
    opt("fr-BE", "Français (Belgique)", "EUR", true, false),
    opt("fr-CH", "Français (Suisse)", "CHF", true, false),
    opt("fr-CA", "Français (Canada)", "CAD", true, false),
    opt("en-US", "English (United States)", "USD", false, true),
    opt("en-GB", "English (United Kingdom)", "GBP", false, true),
    opt("en-CA", "English (Canada)", "CAD", false, true),
    opt("es-ES", "Español (España)", "EUR", true, false),
    opt("es-MX", "Español (México)", "MXN", false, true),
    opt("de-DE", "Deutsch (Deutschland)", "EUR", true, false),
    opt("de-CH", "Deutsch (Schweiz)", "CHF", false, true),
    opt("it-IT", "Italiano (Italia)", "EUR", true, false),
    opt("pt-BR", "Português (Brasil)", "BRL", true, false),
];

pub const DEFAULT_LOCALE: usize = 0;

/// Returns the locale at `index`, falling back to the default.
#[must_use]
pub fn locale(index: usize) -> &'static LocaleOption {
    LOCALES.get(index).unwrap_or(&LOCALES[DEFAULT_LOCALE])
}

/// Finds a locale by its persisted tag (case-insensitive).
#[must_use]
pub fn locale_index(tag: &str) -> Option<usize> {
    LOCALES
        .iter()
        .position(|entry| entry.tag.eq_ignore_ascii_case(tag.trim()))
}

/// Selector label, e.g. `Français (France) — EUR`.
#[must_use]
pub fn locale_display(index: usize) -> String {
    let entry = locale(index);
    format!("{} — {}", entry.label, entry.currency)
}

/// Interface language code (`fr`, `en`…) of a locale.
#[must_use]
pub fn language(index: usize) -> &'static str {
    let tag = locale(index).tag;
    tag.split('-').next().unwrap_or(tag)
}

fn currency_symbol(currency: &str) -> &str {
    match currency {
        "EUR" => "€",
        "USD" | "CAD" | "MXN" => "$",
        "BRL" => "R$",
        "GBP" => "£",
        "JPY" => "¥",
        other => other,
    }
}

fn currency_decimals(currency: &str) -> usize {
    match currency {
        "JPY" | "KRW" | "CLP" | "ISK" | "VND" => 0,
        "BHD" | "KWD" | "OMR" | "JOD" | "TND" => 3,
        _ => 2,
    }
}

/// Formats an amount expressed in the currency's minor unit with the
/// conventions of the chosen locale. The currency itself is never converted.
#[must_use]
pub fn format_price(minor: u64, currency: &str, locale_index: usize) -> String {
    let entry = locale(locale_index);
    let decimals = currency_decimals(currency);
    let divisor = 10_u64.pow(decimals as u32);
    let whole = minor / divisor;
    let number = if decimals == 0 {
        whole.to_string()
    } else {
        let sep = if entry.decimal_comma { ',' } else { '.' };
        format!("{whole}{sep}{:0width$}", minor % divisor, width = decimals)
    };
    let symbol = currency_symbol(currency);
    let word_symbol = symbol.chars().all(|c| c.is_ascii_alphabetic());
    match (entry.symbol_first, word_symbol) {
        (true, true) => format!("{symbol} {number}"),
        (true, false) => format!("{symbol}{number}"),
        (false, _) => format!("{number} {symbol}"),
    }
}


/// Translates launcher-owned interface copy. Game names, store names, metadata,
/// paths and server-provided descriptions are deliberately left untouched.
#[must_use]
pub fn translate(source: &str, locale_index: usize) -> String {
    let lang = language(locale_index);
    let translated = match lang {
        "en" => match source {
            "NAVIGATION" => "NAVIGATION",
            "Bibliothèque" => "Library",
            "Boutique" => "Store",
            "Paramètres" => "Settings",
            "Actualiser" => "Refresh",
            "Annuler" => "Cancel",
            "Détecter les jeux" => "Detect games",
            "Rechercher un jeu…" => "Search for a game…",
            "Nom" => "Name",
            "Plateforme" => "Platform",
            "Trier par" => "Sort by",
            "Afficher plus" => "Show more",
            "Afficher plus de jeux" => "Show more games",
            "Installations détectées" => "Detected installations",
            "Tout importer" => "Import all",
            "Importer" => "Import",
            "En cours…" => "In progress…",
            "Aucune nouvelle installation à importer." => "No new installations to import.",
            "Votre bibliothèque est vide" => "Your library is empty",
            "Lancez la détection pour retrouver les jeux déjà installés sur vos plateformes prises en charge. Rien n'est modifié sur votre disque." => "Scan to find games already installed on supported platforms. Nothing on your disk will be changed.",
            "Aucun résultat" => "No results",
            "Aucun jeu ne correspond à l'ensemble de vos critères. Réinitialisez la recherche et les filtres pour retrouver toute votre bibliothèque." => "No games match your criteria. Reset search and filters to see your full library.",
            "Aucun jeu pour ce filtre" => "No games for this filter",
            "Aucun jeu enregistré ne correspond à cette sélection." => "No saved games match this selection.",
            "Tous" => "All",
            "Core indisponible" => "Core unavailable",
            "Réessayer" => "Retry",
            "Connexion à Amethys Core impossible" => "Unable to connect to Amethys Core",
            "Chargement de la bibliothèque" => "Loading library",
            "Connexion au service local et récupération de vos jeux. Cette opération ne bloque pas l'ouverture du launcher." => "Connecting to the local service and retrieving your games. This will not block the launcher from opening.",
            "Lancer" => "Play",
            "Lancer indisponible" => "Launch unavailable",
            "Exécutable" => "Executable",
            "Ouvrir le dossier" => "Open folder",
            "Jaquette" => "Cover",
            "Par défaut" => "Default",
            "Retirer" => "Remove",
            "Enregistrer" => "Save",
            "Prêt à lancer" => "Ready to launch",
            "À configurer" => "Needs setup",
            "Exécutable invalide" => "Invalid executable",
            "Dossier indisponible" => "Folder unavailable",
            "Installation" => "Installation",
            "Dossier d'installation" => "Installation folder",
            "État du dossier" => "Folder status",
            "Disponibilité" => "Availability",
            "Autres installations détectées" => "Other detected installations",
            "À propos" => "About",
            "Détails techniques" => "Technical details",
            "Retour à la bibliothèque" => "Back to library",
            "Retour à la boutique" => "Back to store",
            "Fiche produit indisponible" => "Product page unavailable",
            "Chargement de la fiche produit…" => "Loading product page…",
            "Aucun jeu sélectionné" => "No game selected",
            "Choisir l'installation à lancer" => "Choose installation to launch",
            "Sélectionnée" => "Selected",
            "Utiliser" => "Use",
            "Définir principale" => "Set as primary",
            "Dossier absent" => "Folder missing",
            "Développeur" => "Developer",
            "Éditeur" => "Publisher",
            "Date de sortie" => "Release date",
            "Boutiques officielles où ce jeu est proposé, d'après le catalogue." => "Official stores listing this game, according to the catalogue.",
            "Aucune boutique officielle ne propose ce jeu dans le catalogue." => "No official store lists this game in the catalogue.",
            "Offres vérifiées" => "Verified offers",
            "Prix bientôt disponible" => "Price coming soon",
            "Gratuit" => "Free",
            "Voir l'offre" => "View offer",
            "Afficher plus de jeux" => "Show more games",
            "Boutique" => "Store",
            "Catalogue" => "Catalogue",
            "Promotions" => "Deals",
            "Résultats de recherche" => "Search results",
            "Pertinence" => "Relevance",
            "Effacer" => "Clear",
            "Tous les jeux" => "All games",
            "Catalogue indisponible" => "Catalogue unavailable",
            "Charger plus de jeux" => "Load more games",
            "Retrouver le jeu" => "Find game",
            "Aucun lien officiel disponible" => "No official link available",
            "Aucune boutique référencée" => "No stores listed",
            "MEILLEUR PRIX" => "BEST PRICE",
            "Vérifié le" => "Verified on",
            "Fin de promo" => "Deal ends",
            "Voir l'offre sur la boutique" => "View offer in store",
            "Retrouver le jeu sur la boutique" => "Find game in store",
            "Comparer les boutiques" => "Compare stores",
            "Général" => "General",
            "Apparence" => "Appearance",
            "Jeux & bibliothèque" => "Games & library",
            "Notifications" => "Notifications",
            "Langue et région" => "Language & region",
            "Langue et devise" => "Language & currency",
            "Page au démarrage" => "Startup page",
            "Choisis la page ouverte au lancement d'Amethys." => "Choose which page opens when Amethys starts.",
            "Après le lancement d'un jeu" => "After launching a game",
            "Fermer automatiquement Amethys lorsque le jeu démarre." => "Automatically close Amethys when the game starts.",
            "Couleur d'accentuation" => "Accent colour",
            "Animations" => "Animations",
            "Désactiver les transitions et effets animés de survol." => "Disable transitions and animated hover effects.",
            "Tri par défaut" => "Default sorting",
            "Ordre utilisé dans la bibliothèque." => "Order used in the library.",
            "Confirmation avant retrait" => "Confirm before removal",
            "Demander une confirmation avant de retirer un jeu." => "Ask for confirmation before removing a game.",
            "Notifications dans le launcher" => "Launcher notifications",
            "Afficher les confirmations. Les erreurs restent toujours visibles." => "Show confirmations. Errors are always visible.",
            "Choisis ta langue et le pays où tu paies." => "Choose your language and the country where you pay.",
            "Configure Amethys selon tes préférences" => "Configure Amethys to your preferences",
            "Retirer de la bibliothèque ?" => "Remove from library?",
            "Seule l'entrée Amethys est retirée. Les fichiers du jeu sur le disque ne sont pas supprimés." => "Only the Amethys entry is removed. Game files on disk are not deleted.",
            "Retirer cette installation ?" => "Remove this installation?",
            "Seul cet emplacement secondaire sera retiré de la bibliothèque. Les fichiers du jeu resteront sur le disque." => "Only this secondary location will be removed from the library. Game files will remain on disk.",
            _ => source,
        },
        "es" => match source {
            "NAVIGATION" => "NAVEGACIÓN",
            "Bibliothèque" => "Biblioteca",
            "Boutique" => "Tienda",
            "Paramètres" => "Ajustes",
            "Actualiser" => "Actualizar",
            "Annuler" => "Cancelar",
            "Détecter les jeux" => "Detectar juegos",
            "Rechercher un jeu…" => "Buscar un juego…",
            "Nom" => "Nombre",
            "Plateforme" => "Plataforma",
            "Trier par" => "Ordenar por",
            "Afficher plus" => "Mostrar más",
            "Installations détectées" => "Instalaciones detectadas",
            "Tout importer" => "Importar todo",
            "Importer" => "Importar",
            "En cours…" => "En curso…",
            "Aucune nouvelle installation à importer." => "No hay nuevas instalaciones que importar.",
            "Votre bibliothèque est vide" => "Tu biblioteca está vacía",
            "Aucun résultat" => "Sin resultados",
            "Aucun jeu pour ce filtre" => "No hay juegos para este filtro",
            "Tous" => "Todos",
            "Core indisponible" => "Core no disponible",
            "Réessayer" => "Reintentar",
            "Connexion à Amethys Core impossible" => "No se puede conectar con Amethys Core",
            "Chargement de la bibliothèque" => "Cargando biblioteca",
            "Lancer" => "Jugar",
            "Lancer indisponible" => "Inicio no disponible",
            "Exécutable" => "Ejecutable",
            "Ouvrir le dossier" => "Abrir carpeta",
            "Jaquette" => "Carátula",
            "Par défaut" => "Predeterminado",
            "Retirer" => "Quitar",
            "Enregistrer" => "Guardar",
            "Prêt à lancer" => "Listo para jugar",
            "À configurer" => "Pendiente de configurar",
            "Exécutable invalide" => "Ejecutable no válido",
            "Dossier indisponible" => "Carpeta no disponible",
            "Installation" => "Instalación",
            "Dossier d'installation" => "Carpeta de instalación",
            "Disponibilité" => "Disponibilidad",
            "À propos" => "Acerca de",
            "Détails techniques" => "Detalles técnicos",
            "Retour à la bibliothèque" => "Volver a la biblioteca",
            "Retour à la boutique" => "Volver a la tienda",
            "Fiche produit indisponible" => "Ficha del producto no disponible",
            "Chargement de la fiche produit…" => "Cargando ficha del producto…",
            "Aucun jeu sélectionné" => "Ningún juego seleccionado",
            "Choisir l'installation à lancer" => "Elegir la instalación para iniciar",
            "Sélectionnée" => "Seleccionada",
            "Utiliser" => "Usar",
            "Définir principale" => "Establecer como principal",
            "Dossier absent" => "Carpeta ausente",
            "Développeur" => "Desarrollador",
            "Éditeur" => "Editor",
            "Date de sortie" => "Fecha de lanzamiento",
            "Offres vérifiées" => "Ofertas verificadas",
            "Prix bientôt disponible" => "Precio próximamente",
            "Gratuit" => "Gratis",
            "Voir l'offre" => "Ver oferta",
            "Catalogue" => "Catálogo",
            "Promotions" => "Ofertas",
            "Résultats de recherche" => "Resultados de búsqueda",
            "Pertinence" => "Relevancia",
            "Effacer" => "Borrar",
            "Tous les jeux" => "Todos los juegos",
            "Catalogue indisponible" => "Catálogo no disponible",
            "Charger plus de jeux" => "Cargar más juegos",
            "Retrouver le jeu" => "Encontrar juego",
            "Aucun lien officiel disponible" => "No hay enlace oficial disponible",
            "Aucune boutique référencée" => "No hay tiendas registradas",
            "MEILLEUR PRIX" => "MEJOR PRECIO",
            "Vérifié le" => "Verificado el",
            "Fin de promo" => "Fin de la oferta",
            "Comparer les boutiques" => "Comparar tiendas",
            "Général" => "General",
            "Apparence" => "Apariencia",
            "Jeux & bibliothèque" => "Juegos y biblioteca",
            "Notifications" => "Notificaciones",
            "Langue et région" => "Idioma y región",
            "Langue et devise" => "Idioma y moneda",
            "Page au démarrage" => "Página de inicio",
            "Après le lancement d'un jeu" => "Después de iniciar un juego",
            "Couleur d'accentuation" => "Color de acento",
            "Animations" => "Animaciones",
            "Tri par défaut" => "Orden predeterminado",
            "Confirmation avant retrait" => "Confirmar antes de quitar",
            "Notifications dans le launcher" => "Notificaciones del launcher",
            "Configure Amethys selon tes préférences" => "Configura Amethys según tus preferencias",
            "Retirer de la bibliothèque ?" => "¿Quitar de la biblioteca?",
            "Retirer cette installation ?" => "¿Quitar esta instalación?",
            _ => source,
        },
        "de" => match source {
            "NAVIGATION" => "NAVIGATION",
            "Bibliothèque" => "Bibliothek",
            "Boutique" => "Store",
            "Paramètres" => "Einstellungen",
            "Actualiser" => "Aktualisieren",
            "Annuler" => "Abbrechen",
            "Détecter les jeux" => "Spiele erkennen",
            "Rechercher un jeu…" => "Spiel suchen…",
            "Nom" => "Name",
            "Plateforme" => "Plattform",
            "Trier par" => "Sortieren nach",
            "Afficher plus" => "Mehr anzeigen",
            "Installations détectées" => "Erkannte Installationen",
            "Tout importer" => "Alle importieren",
            "Importer" => "Importieren",
            "En cours…" => "Wird ausgeführt…",
            "Aucune nouvelle installation à importer." => "Keine neuen Installationen zum Importieren.",
            "Votre bibliothèque est vide" => "Deine Bibliothek ist leer",
            "Aucun résultat" => "Keine Ergebnisse",
            "Aucun jeu pour ce filtre" => "Keine Spiele für diesen Filter",
            "Tous" => "Alle",
            "Core indisponible" => "Core nicht verfügbar",
            "Réessayer" => "Erneut versuchen",
            "Connexion à Amethys Core impossible" => "Verbindung mit Amethys Core nicht möglich",
            "Chargement de la bibliothèque" => "Bibliothek wird geladen",
            "Lancer" => "Starten",
            "Lancer indisponible" => "Start nicht verfügbar",
            "Exécutable" => "Ausführbare Datei",
            "Ouvrir le dossier" => "Ordner öffnen",
            "Jaquette" => "Cover",
            "Par défaut" => "Standard",
            "Retirer" => "Entfernen",
            "Enregistrer" => "Speichern",
            "Prêt à lancer" => "Startbereit",
            "À configurer" => "Einrichtung erforderlich",
            "Exécutable invalide" => "Ungültige ausführbare Datei",
            "Dossier indisponible" => "Ordner nicht verfügbar",
            "Installation" => "Installation",
            "Dossier d'installation" => "Installationsordner",
            "Disponibilité" => "Verfügbarkeit",
            "À propos" => "Über",
            "Détails techniques" => "Technische Details",
            "Retour à la bibliothèque" => "Zurück zur Bibliothek",
            "Retour à la boutique" => "Zurück zum Store",
            "Fiche produit indisponible" => "Produktseite nicht verfügbar",
            "Chargement de la fiche produit…" => "Produktseite wird geladen…",
            "Aucun jeu sélectionné" => "Kein Spiel ausgewählt",
            "Choisir l'installation à lancer" => "Installation zum Starten auswählen",
            "Sélectionnée" => "Ausgewählt",
            "Utiliser" => "Verwenden",
            "Définir principale" => "Als primär festlegen",
            "Dossier absent" => "Ordner fehlt",
            "Développeur" => "Entwickler",
            "Éditeur" => "Publisher",
            "Date de sortie" => "Veröffentlichungsdatum",
            "Offres vérifiées" => "Geprüfte Angebote",
            "Prix bientôt disponible" => "Preis bald verfügbar",
            "Gratuit" => "Kostenlos",
            "Voir l'offre" => "Angebot ansehen",
            "Catalogue" => "Katalog",
            "Promotions" => "Angebote",
            "Résultats de recherche" => "Suchergebnisse",
            "Pertinence" => "Relevanz",
            "Effacer" => "Löschen",
            "Tous les jeux" => "Alle Spiele",
            "Catalogue indisponible" => "Katalog nicht verfügbar",
            "Charger plus de jeux" => "Weitere Spiele laden",
            "Retrouver le jeu" => "Spiel finden",
            "Aucun lien officiel disponible" => "Kein offizieller Link verfügbar",
            "Aucune boutique référencée" => "Keine Stores aufgeführt",
            "MEILLEUR PRIX" => "BESTER PREIS",
            "Vérifié le" => "Geprüft am",
            "Fin de promo" => "Angebot endet",
            "Comparer les boutiques" => "Stores vergleichen",
            "Général" => "Allgemein",
            "Apparence" => "Erscheinungsbild",
            "Jeux & bibliothèque" => "Spiele & Bibliothek",
            "Notifications" => "Benachrichtigungen",
            "Langue et région" => "Sprache & Region",
            "Langue et devise" => "Sprache & Währung",
            "Page au démarrage" => "Startseite",
            "Après le lancement d'un jeu" => "Nach dem Start eines Spiels",
            "Couleur d'accentuation" => "Akzentfarbe",
            "Animations" => "Animationen",
            "Tri par défaut" => "Standardsortierung",
            "Confirmation avant retrait" => "Vor dem Entfernen bestätigen",
            "Notifications dans le launcher" => "Launcher-Benachrichtigungen",
            "Configure Amethys selon tes préférences" => "Passe Amethys an deine Vorlieben an",
            "Retirer de la bibliothèque ?" => "Aus Bibliothek entfernen?",
            "Retirer cette installation ?" => "Diese Installation entfernen?",
            _ => source,
        },
        "it" => match source {
            "Bibliothèque" => "Libreria",
            "Boutique" => "Negozio",
            "Paramètres" => "Impostazioni",
            "Actualiser" => "Aggiorna",
            "Annuler" => "Annulla",
            "Détecter les jeux" => "Rileva giochi",
            "Rechercher un jeu…" => "Cerca un gioco…",
            "Nom" => "Nome",
            "Plateforme" => "Piattaforma",
            "Trier par" => "Ordina per",
            "Afficher plus" => "Mostra altro",
            "Importer" => "Importa",
            "En cours…" => "In corso…",
            "Votre bibliothèque est vide" => "La tua libreria è vuota",
            "Aucun résultat" => "Nessun risultato",
            "Tous" => "Tutti",
            "Réessayer" => "Riprova",
            "Lancer" => "Avvia",
            "Exécutable" => "Eseguibile",
            "Ouvrir le dossier" => "Apri cartella",
            "Jaquette" => "Copertina",
            "Par défaut" => "Predefinito",
            "Retirer" => "Rimuovi",
            "Enregistrer" => "Salva",
            "Prêt à lancer" => "Pronto per l'avvio",
            "À configurer" => "Da configurare",
            "Exécutable invalide" => "Eseguibile non valido",
            "Dossier indisponible" => "Cartella non disponibile",
            "Installation" => "Installazione",
            "À propos" => "Informazioni",
            "Détails techniques" => "Dettagli tecnici",
            "Retour à la bibliothèque" => "Torna alla libreria",
            "Retour à la boutique" => "Torna al negozio",
            "Fiche produit indisponible" => "Scheda prodotto non disponibile",
            "Chargement de la fiche produit…" => "Caricamento della scheda prodotto…",
            "Aucun jeu sélectionné" => "Nessun gioco selezionato",
            "Choisir l'installation à lancer" => "Scegli l'installazione da avviare",
            "Sélectionnée" => "Selezionata",
            "Utiliser" => "Usa",
            "Définir principale" => "Imposta come principale",
            "Dossier absent" => "Cartella assente",
            "Développeur" => "Sviluppatore",
            "Éditeur" => "Editore",
            "Date de sortie" => "Data di uscita",
            "Offres vérifiées" => "Offerte verificate",
            "Prix bientôt disponible" => "Prezzo disponibile a breve",
            "Gratuit" => "Gratis",
            "Voir l'offre" => "Vedi offerta",
            "Catalogue" => "Catalogo",
            "Promotions" => "Promozioni",
            "Résultats de recherche" => "Risultati di ricerca",
            "Effacer" => "Cancella",
            "Tous les jeux" => "Tutti i giochi",
            "Catalogue indisponible" => "Catalogo non disponibile",
            "Général" => "Generale",
            "Apparence" => "Aspetto",
            "Jeux & bibliothèque" => "Giochi e libreria",
            "Notifications" => "Notifiche",
            "Langue et région" => "Lingua e regione",
            "Langue et devise" => "Lingua e valuta",
            "Page au démarrage" => "Pagina iniziale",
            "Animations" => "Animazioni",
            "Tri par défaut" => "Ordinamento predefinito",
            "Retirer de la bibliothèque ?" => "Rimuovere dalla libreria?",
            _ => source,
        },
        "pt" => match source {
            "Bibliothèque" => "Biblioteca",
            "Boutique" => "Loja",
            "Paramètres" => "Configurações",
            "Actualiser" => "Atualizar",
            "Annuler" => "Cancelar",
            "Détecter les jeux" => "Detectar jogos",
            "Rechercher un jeu…" => "Buscar um jogo…",
            "Nom" => "Nome",
            "Plateforme" => "Plataforma",
            "Trier par" => "Ordenar por",
            "Afficher plus" => "Mostrar mais",
            "Importer" => "Importar",
            "En cours…" => "Em andamento…",
            "Votre bibliothèque est vide" => "Sua biblioteca está vazia",
            "Aucun résultat" => "Nenhum resultado",
            "Tous" => "Todos",
            "Réessayer" => "Tentar novamente",
            "Lancer" => "Iniciar",
            "Exécutable" => "Executável",
            "Ouvrir le dossier" => "Abrir pasta",
            "Jaquette" => "Capa",
            "Par défaut" => "Padrão",
            "Retirer" => "Remover",
            "Enregistrer" => "Salvar",
            "Prêt à lancer" => "Pronto para iniciar",
            "À configurer" => "Precisa configurar",
            "Exécutable invalide" => "Executável inválido",
            "Dossier indisponible" => "Pasta indisponível",
            "Installation" => "Instalação",
            "À propos" => "Sobre",
            "Détails techniques" => "Detalhes técnicos",
            "Retour à la bibliothèque" => "Voltar à biblioteca",
            "Retour à la boutique" => "Voltar à loja",
            "Fiche produit indisponible" => "Página do produto indisponível",
            "Chargement de la fiche produit…" => "Carregando página do produto…",
            "Aucun jeu sélectionné" => "Nenhum jogo selecionado",
            "Choisir l'installation à lancer" => "Escolher instalação para iniciar",
            "Sélectionnée" => "Selecionada",
            "Utiliser" => "Usar",
            "Définir principale" => "Definir como principal",
            "Dossier absent" => "Pasta ausente",
            "Développeur" => "Desenvolvedor",
            "Éditeur" => "Editora",
            "Date de sortie" => "Data de lançamento",
            "Offres vérifiées" => "Ofertas verificadas",
            "Prix bientôt disponible" => "Preço em breve",
            "Gratuit" => "Grátis",
            "Voir l'offre" => "Ver oferta",
            "Catalogue" => "Catálogo",
            "Promotions" => "Promoções",
            "Résultats de recherche" => "Resultados da pesquisa",
            "Effacer" => "Limpar",
            "Tous les jeux" => "Todos os jogos",
            "Catalogue indisponible" => "Catálogo indisponível",
            "Général" => "Geral",
            "Apparence" => "Aparência",
            "Jeux & bibliothèque" => "Jogos e biblioteca",
            "Notifications" => "Notificações",
            "Langue et région" => "Idioma e região",
            "Langue et devise" => "Idioma e moeda",
            "Page au démarrage" => "Página inicial",
            "Animations" => "Animações",
            "Tri par défaut" => "Ordenação padrão",
            "Retirer de la bibliothèque ?" => "Remover da biblioteca?",
            _ => source,
        },
        _ => source,
    };
    translated.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tag_round_trips() {
        for (index, entry) in LOCALES.iter().enumerate() {
            assert_eq!(locale_index(entry.tag), Some(index));
        }
        assert_eq!(locale_index("xx-YY"), None);
        assert_eq!(locale(999).tag, "fr-FR");
    }

    #[test]
    fn prices_follow_locale_conventions_without_conversion() {
        let fr = locale_index("fr-FR").unwrap();
        let us = locale_index("en-US").unwrap();
        let ch = locale_index("de-CH").unwrap();
        assert_eq!(format_price(5999, "EUR", fr), "59,99 €");
        assert_eq!(format_price(5999, "USD", us), "$59.99");
        assert_eq!(format_price(5999, "CHF", ch), "CHF 59.99");
        assert_eq!(format_price(5980, "JPY", us), "¥5980");
        assert_eq!(locale_display(fr), "Français (France) — EUR");
        assert_eq!(translate("Bibliothèque", us), "Library");
        assert_eq!(
            translate("Bibliothèque", locale_index("es-ES").unwrap()),
            "Biblioteca"
        );
        assert_eq!(translate("Paramètres", locale_index("de-DE").unwrap()), "Einstellungen");
    }
}
