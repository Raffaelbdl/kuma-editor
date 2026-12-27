# Japanese and other CJK type

## Glyph forms

A character no font in the stack has is drawn by the machine's fallback, chosen by the page's language.
Under `lang="en"` on Linux that is Simplified Chinese.

1. `list_fonts` must show `han` and `kana` for any family setting Japanese.
2. Simplest: `add_font` the whole Noto collection
   (`/usr/share/fonts/opentype/noto/NotoSerifCJK-SemiBold.ttc`) and name the family **"Noto Serif CJK
   JP"**. To shrink it, `scripts/subset_jp_fonts.py`; check the family name it reports before entries use it.
3. Set the entry's `lang` var to `ja`. Japanese inside another language gets its own element:
   `<span id="name" lang="ja">`, filled with `text("name", vars.name)`.
4. Give components a fallback var:
   ```json
   "jp": { "type": "font", "default": "Noto Serif CJK JP", "label": "Japanese fallback" }
   ```
   ```css
   font-family: var(--var-font), var(--var-jp, serif), serif;
   ```
5. `validate_project` names what is wrong: `glyphs_missing`, `cjk_lang`.
6. Vertical: `writing-mode: vertical-rl; text-orientation: upright`.

## Meaning

- Teach a kanji by its verb, not only its on'yomi: 起 起こす *start it*, 承 承ける *take it up*,
  転 転がす *turn it over*, 結 結ぶ *tie it up*.
- Gloss every sound effect ("ドン" → "(DON!)") and needed word, reading and meaning in one small label.
- Have someone who reads Japanese check them.
