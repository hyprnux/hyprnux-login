import { fallbackChain, parseTag } from "../../../services/i18n/locale.mjs";
import { filterRows, fold } from "../../../services/search/TextFold.mjs";
import { checkHostname, checkName } from "./WizardProtocol.mjs";

/**
 * What the wizard's lists show, and how they are searched and walked. Pure:
 * takes the engine's catalogue items (WizardProtocol.parseReply) and the
 * display data the screen looks up (a language's own name, a translated
 * layout name), and returns rows. No I/O, no QML.
 *
 * A row is `{ id, label, caption, group, search }`: `label` is the main line,
 * `caption` a small second one (""), `group` the section it sits under ("" for
 * none) and `search` the text a query is matched against; a zone's row also has
 * `country` ("" when the engine gave none). Every string in a row is drawn as
 * plain text.
 */

// The folding is services/search/TextFold.mjs's, shared with the app library; this module hands it on to its callers.
export { filterRows, fold };

/** Copies of `rows`, each with `heading`: its group's name on the first row of the group, "" on the others. */
export function markHeadings(rows) {
    let last = null;
    return rows.map((row) => {
        const heading = row.group !== "" && row.group !== last ? row.group : "";
        last = row.group;
        return Object.assign({}, row, { heading: heading });
    });
}

/** Upper-cases the first letter ("français" reads "Français"). */
export function capitalize(text) {
    return text === "" ? "" : text.charAt(0).toUpperCase() + text.slice(1);
}

// -- Languages --

/** The BCP 47 tag of a locale name: `fr_FR.UTF-8` is `fr-FR`; a modifier (`@latin`) is dropped. */
export function languageTag(id) {
    const base = String(id).replace(/\.UTF-8$/, "").replace(/@.*$/, "");
    const parsed = parseTag(base);
    return parsed === null ? "" : base.replace(/_/g, "-");
}

/**
 * Whether the greeter has a catalogue of its own for locale `id`: one of
 * `tags` (the catalogue files' tags) is on its fallback chain. English is the
 * last fallback of every chain, so it only counts for an English locale.
 */
export function hasCatalogue(id, tags) {
    const tag = languageTag(id);
    if (tag === "") return false;
    const parsed = parseTag(tag);
    const chain = fallbackChain(tag);
    const own = parsed.language === "en" ? chain : chain.slice(0, -1);
    return own.some((step) => tags.indexOf(step) >= 0);
}

/**
 * The language rows: the `ids` the engine listed that the greeter has a
 * catalogue for, each by its own name when `names(id)` gives one
 * (`{ language, territory }`, either may be ""), else by its id. The caption
 * is the id without `.UTF-8`. Sorted by label (case and accents ignored).
 */
export function languageRows(ids, tags, names) {
    const rows = [];
    for (const id of ids) {
        if (!hasCatalogue(id, tags)) continue;
        const own = names(id) || {};
        const language = capitalize(own.language || "");
        const territory = own.territory || "";
        const plain = id.replace(/\.UTF-8$/, "");
        const label = language === "" ? plain : territory === "" ? language : language + " (" + territory + ")";
        rows.push({
            id: id, label: label, caption: language === "" ? "" : plain, group: "", search: fold(label + " " + plain)
        });
    }
    const order = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
    return rows.sort((a, b) => order(fold(a.label), fold(b.label)) || order(a.id, b.id));
}

/** The id of the language to select when none is chosen yet: the UI language's own locale, else any of its language. */
export function preselectLanguage(rows, uiLanguage) {
    const parsed = parseTag(String(uiLanguage || ""));
    if (parsed === null) return "";
    const wanted = String(uiLanguage).replace(/_/g, "-").toLowerCase();
    const exact = rows.find((row) => languageTag(row.id).toLowerCase() === wanted);
    if (exact) return exact.id;
    const same = rows.find((row) => {
        const own = parseTag(languageTag(row.id));
        return own !== null && own.language === parsed.language;
    });
    return same ? same.id : "";
}

// -- Keyboard --

/** A layout's or a variant's row: its own name (`own`, "" for none) or else the system's English one. */
function namedRow(item, own) {
    const label = own !== "" ? own : item.name;
    return {
        id: item.id, label: label, caption: item.id, group: "", search: fold(label + " " + item.name + " " + item.id)
    };
}

/**
 * The layout rows: `translate(id)` gives the greeter's own name for a layout
 * ("" when it has none), else the system's English `name` is shown as it is.
 */
export function layoutRows(items, translate) {
    return items.map((item) => namedRow(item, translate(item.id)));
}

/** The variant rows of one layout, the layout's default first (`defaultLabel`, id ""). */
export function variantRows(items, translate, defaultLabel) {
    const rows = [{ id: "", label: defaultLabel, caption: "", group: "", search: fold(defaultLabel) }];
    for (const item of items) rows.push(namedRow(item, translate(item.id)));
    return rows;
}

// -- Time zones --

/**
 * A zone's offset from UTC (`seconds` east of it, the one in force today, as the engine reads it) as it is shown: "UTC+01:00", "UTC-03:30", "UTC" for
 * none; seconds past the minute are not shown. "" when there is no offset to show (not a whole number).
 */
export function utcOffsetText(seconds) {
    if (!Number.isInteger(seconds)) return "";
    const minutes = Math.trunc(Math.abs(seconds) / 60);
    if (minutes === 0) return "UTC";
    const two = (n) => (n < 10 ? "0" : "") + n;
    return "UTC" + (seconds < 0 ? "-" : "+") + two(Math.floor(minutes / 60)) + ":" + two(minutes % 60);
}

/**
 * The zone's rows: the city (last component) as the label, the area above it as section, and as caption what
 * lies between them and the zone's offset from UTC when the engine gave one ("Argentina · UTC-03:00"). The
 * offset is for display only: a query is matched against the names, never against it. `country` is the zone's
 * country when the engine gave one, else "" (preselectZone).
 */
export function zoneRows(items) {
    return items.map((item) => {
        const parts = item.id.split("/").map((part) => part.replace(/_/g, " "));
        const city = parts[parts.length - 1];
        const area = parts.slice(0, -1).join(" / ");
        const between = parts.length > 2 ? parts.slice(1, -1).join(" / ") : "";
        const caption = [between, utcOffsetText(item.utc_offset)].filter((part) => part !== "").join(" \u00b7 ");
        return { id: item.id, label: city, caption: caption, group: parts.length > 1 ? parts[0] : "",
                 search: fold(area + " " + city + " " + item.id), country: item.country || "" };
    });
}

/**
 * The zone of each country that has more than one in the system's zone.tab (tzdata 2026f: 31 countries): the
 * capital's zone, or the most populous one where the capital has none of its own. A country with a single
 * zone needs no entry: that zone is its default. zone.tab lists a country's zones in geographic order, not by
 * population (its first zone is America/St_Johns for CA, Australia/Lord_Howe for AU), so the first is never
 * taken. Entries where the choice is not a capital: US New York (most populous), CA Toronto, AU Sydney, BR
 * São Paulo, KZ Almaty (Astana keeps the same zone), PS Hebron (the larger population), AQ McMurdo and UM Wake
 * (the largest station, no resident population). A new tzdata that splits another country leaves it with no
 * default until it is added here: never a guess.
 */
export const COUNTRY_ZONES = Object.freeze({
    AQ: "Antarctica/McMurdo", AR: "America/Argentina/Buenos_Aires", AU: "Australia/Sydney",
    BR: "America/Sao_Paulo", CA: "America/Toronto", CD: "Africa/Kinshasa", CL: "America/Santiago",
    CN: "Asia/Shanghai", CY: "Asia/Nicosia", DE: "Europe/Berlin", EC: "America/Guayaquil", ES: "Europe/Madrid",
    FM: "Pacific/Pohnpei", GL: "America/Nuuk", ID: "Asia/Jakarta", KI: "Pacific/Tarawa", KZ: "Asia/Almaty",
    MH: "Pacific/Majuro", MN: "Asia/Ulaanbaatar", MX: "America/Mexico_City", MY: "Asia/Kuala_Lumpur",
    NZ: "Pacific/Auckland", PF: "Pacific/Tahiti", PG: "Pacific/Port_Moresby", PS: "Asia/Hebron",
    PT: "Europe/Lisbon", RU: "Europe/Moscow", UA: "Europe/Kyiv", UM: "Pacific/Wake", US: "America/New_York",
    UZ: "Asia/Tashkent"
});

/** The country of a locale name or tag (`fr_FR.UTF-8` is "FR"): its two-letter territory, else "" (`C`, `eo`, `es_419`). */
export function localeCountry(locale) {
    const parsed = parseTag(languageTag(locale === undefined || locale === null ? "" : locale));
    return parsed !== null && parsed.region !== null && /^[A-Z]{2}$/.test(parsed.region) ? parsed.region : "";
}

/**
 * The id of the zone to select when none is chosen yet, from the country of `locale` (localeCountry): the
 * country's COUNTRY_ZONES entry, else its only zone among `rows` (zoneRows); "" when the locale has no
 * territory, the country has no zone in the list, or it has several and no entry. No network, no clock.
 */
export function preselectZone(rows, locale) {
    const country = localeCountry(locale);
    if (country === "") return "";
    const zones = rows.filter((row) => row.country === country);
    if (Object.prototype.hasOwnProperty.call(COUNTRY_ZONES, country)) {
        const wanted = COUNTRY_ZONES[country];
        return zones.some((row) => row.id === wanted) ? wanted : "";
    }
    return zones.length === 1 ? zones[0].id : "";
}

// -- Moving through a list --

/** The id `delta` rows from `selected`, clamped; with nothing selected, the first (down) or the last (up). */
export function step(rows, selected, delta) {
    if (rows.length === 0) return "";
    const at = rows.findIndex((row) => row.id === selected);
    if (at < 0) return rows[delta < 0 ? rows.length - 1 : 0].id;
    return rows[Math.max(0, Math.min(rows.length - 1, at + delta))].id;
}

/** `selected` when a row has it, else the first row's id ("" for none): the selection a shorter list keeps. */
export function keepOrFirst(rows, selected) {
    if (rows.some((row) => row.id === selected)) return selected;
    return rows.length > 0 ? rows[0].id : "";
}

// -- Computer name --

/** The string key of the line shown under the field for a rule `code` WizardProtocol.checkHostname returned. */
export function hostnameErrorKey(code) {
    const known = ["empty", "too-long", "bad-char", "bad-shape"];
    return "shell.ui.greeter.wizard.hostname.error." + (known.indexOf(code) >= 0 ? code : "bad-char");
}

// -- The account --

const _ACCOUNT_CODES = Object.freeze({
    name: ["empty", "too-long", "bad-char", "bad-shape", "reserved"],
    fullName: ["too-long", "bad-char", "leading-or-trailing-space"],
    password: ["too-short", "too-long", "has-nul"]
});

/** The letters NFD does not part from their mark, and how a login spells each. */
const _SPELLED = Object.freeze({ "œ": "oe", "æ": "ae", "ß": "ss", "ø": "o", "ł": "l", "đ": "d", "ı": "i" });
const _SPELLED_RE = new RegExp("[" + Object.keys(_SPELLED).join("") + "]", "g");

/**
 * The first word of a name, as a login could spell it: lower case, accents
 * dropped from their letters (é is e), the letters NFD keeps whole spelled
 * out (œ, æ and ß are oe, ae and ss; ø, ł, đ and ı are o, l, d and i), then
 * only `a-z`, `0-9`, `_` and `-` kept. "" when nothing is left. Not cut and
 * not checked: each name built from it has its own rule.
 */
export function nameWord(name) {
    const word = String(name === undefined || name === null ? "" : name).trim().split(/\s+/)[0];
    return word.toLowerCase()
        .normalize("NFD")
        .replace(_SPELLED_RE, (letter) => _SPELLED[letter])
        .replace(/[^a-z0-9_-]/g, "");
}

/**
 * The user name the account screen proposes for `name` (its first word,
 * nameWord): from its first letter or `_`, 32 characters at most, and only
 * a name WizardProtocol.checkName takes ("" otherwise: a reserved name, or
 * nothing left).
 */
export function suggestUserName(name) {
    const user = nameWord(name).replace(/^[^a-z_]+/, "").slice(0, 32);
    return checkName(user) === null ? user : "";
}

/**
 * The computer name the wizard proposes for the account's `name` (its first
 * word, nameWord, with no `_` and no `-` at either end) or, when nothing is
 * left of it (empty, or written in another script), for its `userName` the
 * same way: `hyprnux-de-<word>` when `language` (a locale name or a tag) is
 * French, `hyprnux-<word>` otherwise. Cut at 63 bytes with no `-` left at the
 * end, and only a name WizardProtocol.checkHostname takes ("" otherwise, and
 * when nothing is left of either name: never a bare `hyprnux-de-`).
 */
export function suggestHostname(name, userName, language) {
    const word = (text) => nameWord(text).replace(/_/g, "").replace(/^-+|-+$/g, "");
    const own = word(name) || word(userName);
    if (own === "") return "";
    const tag = parseTag(languageTag(language === undefined || language === null ? "" : language));
    const host = ((tag !== null && tag.language === "fr" ? "hyprnux-de-" : "hyprnux-") + own)
        .slice(0, 63).replace(/-+$/, "");
    return checkHostname(host) === null ? host : "";
}

/** The key of the line shown when the two passwords differ. */
export const ACCOUNT_MISMATCH_KEY = "shell.ui.greeter.wizard.account.error.mismatch";

/**
 * The string key of the line shown for a rule `code` that a WizardProtocol check of `field` ("name",
 * "fullName" or "password") returned: a key per code, `invalid` for one that is not listed. Never any value.
 */
export function accountErrorKey(field, code) {
    const codes = Object.prototype.hasOwnProperty.call(_ACCOUNT_CODES, field) ? _ACCOUNT_CODES[field] : [];
    const listed = codes.indexOf(code) >= 0;
    return "shell.ui.greeter.wizard.account.error." + field + "." + (listed ? code : "invalid");
}

// -- The disk passphrase --

/** The lines shown when the two passphrases differ, and when the new one is the old one. */
export const PASSPHRASE_MISMATCH_KEY = "shell.ui.greeter.wizard.passphrase.error.mismatch";
export const PASSPHRASE_SAME_KEY = "shell.ui.greeter.wizard.passphrase.error.same";

/** The string key of the line shown for a rule `code` WizardProtocol.checkPassword or checkOldKey returned. */
export function passphraseErrorKey(code) {
    const known = ["too-short", "too-long", "has-nul"];
    return "shell.ui.greeter.wizard.passphrase.error." + (known.indexOf(code) >= 0 ? code : "invalid");
}
