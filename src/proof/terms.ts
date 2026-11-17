/**
 * AdOps words Harper should treat as correct. Add a line to extend the list.
 * Matching is case-insensitive. This does not skip every uppercase token.
 */
export const ADOPS_TERMS = [
  "dv360",
  "cm360",
  "demandgen",
  "youtube",
  "meta",
  "display",
  "social",
  "pmp",
  "io",
  "line",
  "item",
  "trafficking",
  "qa",
  "creative",
  "placement",
  "campaign",
  "evergreen",
  "geo",
  "targeting",
  "ctr",
  "cpa",
  "cpv",
  "vtr",
  "ittt",
  "newcomer",
  "tci",
  "tda",
  "sot",
  "notda",
  "otda",
  "facebook",
  "googleads",
  "floodlight",
  "multicultural",
  "eod",
  "utm",
  "roas",
  "cpm",
  "cpc",
  "kpi",
  "adops",
  "ttd",
  "dsp",
  "ssp",
  "ctv",
  "ott",
  "dooh",
  "dco",
  "gdn",
  "sa360",
];

/** Region and language codes that appear inside campaign names. */
export const REGION_CODES = [
  "us",
  "uk",
  "ca",
  "au",
  "nz",
  "in",
  "sg",
  "ae",
  "br",
  "mx",
  "jp",
  "kr",
  "cn",
  "tw",
  "hk",
  "de",
  "fr",
  "es",
  "it",
  "nl",
  "ie",
  "za",
  "ph",
  "th",
  "vn",
  "id",
  "my",
  "latam",
  "emea",
  "apac",
  "anz",
  "dach",
  "mena",
  "nordics",
  "uki",
  "gcc",
];

export const LANGUAGE_CODES = ["en", "es", "fr", "pt", "de", "zh", "ja", "ko", "ar", "hi", "nl", "hans", "hant"];

/**
 * Hide mixed campaign identifiers from spelling.
 * Underscore compounds (`Name_TDA_2026_JanDec`) and tokens that contain a digit.
 * Plain unknown words, including all-caps words, stay eligible for checking.
 */
export const CAMPAIGN_MASK = "[A-Za-z0-9]+(?:_[A-Za-z0-9]+)+|\\b\\d+[A-Za-z][A-Za-z0-9]*\\b|\\b[A-Za-z]+\\d[A-Za-z0-9]*\\b";

const LISTED = new Set(
  [...ADOPS_TERMS, ...REGION_CODES, ...LANGUAGE_CODES].map((word) => word.toLowerCase()),
);

export function dictionaryWords(): string[] {
  return [...LISTED];
}

/** True when the token is one of our listed terms, in any letter case. */
export function isListedTerm(word: string): boolean {
  return LISTED.has(word.toLowerCase());
}
