import { describe, it, expect } from 'bun:test'
import { deflateSync } from 'node:zlib'
import { pdfHasText, pdfTexts } from '../../../e2e/tests/helpers/pdf-text'

/**
 * The e2e specs' PDF reader (`e2e/tests/helpers/pdf-text.ts`) reads a ligature as its letters (#992).
 *
 * DejaVu Sans, the print's font, sets "fi", "fl", "ff", "ffi" and "ffl" as one glyph, and Chromium's ToUnicode map
 * names that glyph by the ligature's own character (U+FB01 "ﬁ", U+FB03 "ﬃ" …). The reader took that character as it
 * was, so a spec's text with such a pair was not found on a PDF that printed it: the nightly's
 * `party-identity-print.spec.ts` failed whenever its `Date.now().toString(36)` stamp held one ("mx37bfia").
 *
 * The PDF here is built by hand, as Chromium writes one: a deflated ToUnicode map and a deflated content stream whose
 * text runs are glyph ids.
 */

const glyphs: Array<[string, number]> = [
  ['o', 0x006f], ['ﬃ', 0xfb03], ['c', 0x0063], ['e', 0x0065], [' ', 0x0020],
  ['Т', 0x0422], ['е', 0x0435], ['с', 0x0441], ['т', 0x0442], ['и', 0x0438], ['й', 0x0439], ['ﬁ', 0xfb01], ['a', 0x0061],
]
const hex4 = (n: number) => n.toString(16).toUpperCase().padStart(4, '0')
const idOf = (ch: string) => hex4(glyphs.findIndex(([c]) => c === ch) + 1)

/** A run of glyph ids, one per character of `text` (a ligature character is one glyph). */
const run = (text: string) => `<${[...text].map(idOf).join('')}>`

function pdfOf(text: string): Buffer {
  const cmap = [
    '/CIDInit /ProcSet findresource begin', '12 dict begin', 'begincmap',
    '1 begincodespacerange', '<0000> <FFFF>', 'endcodespacerange',
    `${glyphs.length} beginbfchar`, ...glyphs.map(([, cp], i) => `<${hex4(i + 1)}> <${hex4(cp)}>`), 'endbfchar',
    'endcmap', 'CMapName currentdict /CMap defineresource pop', 'end', 'end',
  ].join('\n')
  // Word by word, as Chromium positions a run.
  const content = `BT\n/F1 9 Tf\n[${text.split(' ').map(run).join(' -250 ')}] TJ\nET`
  const stream = (n: number, body: string) => {
    const packed = deflateSync(Buffer.from(body, 'latin1'))
    return Buffer.concat([
      Buffer.from(`${n} 0 obj\n<< /Length ${packed.length} /Filter /FlateDecode >>\nstream\n`, 'latin1'),
      packed,
      Buffer.from('\nendstream\nendobj\n', 'latin1'),
    ])
  }
  return Buffer.concat([Buffer.from('%PDF-1.4\n', 'latin1'), stream(1, cmap), stream(2, content), Buffer.from('%%EOF\n', 'latin1')])
}

describe('pdf-text: a ligature reads as its letters', () => {
  const pdf = pdfOf('oﬃce Тестий aﬁ')

  it('finds a word printed with a ligature glyph', () => {
    expect(pdfHasText(pdf, 'office')).toBe(true)
    expect(pdfHasText(pdf, 'afi')).toBe(true)
    expect(pdfTexts(pdf).join('')).not.toMatch(/[ﬀ-ﬆ]/)
  })

  it('leaves Cyrillic as it is printed, й included', () => {
    expect(pdfHasText(pdf, 'Тестий')).toBe(true)
    expect(pdfHasText(pdf, 'office Тестий afi')).toBe(true)
  })

  it('still says no to a word the PDF does not print', () => {
    expect(pdfHasText(pdf, 'offset')).toBe(false)
    expect(pdfHasText(pdf, 'Тестии')).toBe(false)
  })
})
