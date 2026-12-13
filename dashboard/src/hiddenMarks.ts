const HIDES_HOW_IT_READS = /[\u00ad\u034f\u061c\u115f\u1160\u180e\u200b-\u200f\u202a-\u202e\u2060-\u2064\u2066-\u206f\u3164\ufeff\uffa0\u{e0000}-\u{e007f}\u{e0100}-\u{e01ef}]/gu

export function markedHidden(text: string): string {
  return text.replace(HIDES_HOW_IT_READS, (found) => '<U+' + (found.codePointAt(0) ?? 0).toString(16).toUpperCase().padStart(4, '0') + '>')
}
