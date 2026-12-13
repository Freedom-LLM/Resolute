import { PageActionButton } from './PageActions'
import { usePageGrantsForTheSession } from './decideAsk'
import { useState } from 'react'
import ConfirmAction from './ConfirmAction'
import { ICON_GROUPS, PROMPT_ICONS, PromptGlyph } from './PromptIcons'
import { PROMPT_COLORS, normalizeHex, tileStyle } from './PromptColors'
import type { Prompt } from './Library'
import { useSubmitOnce } from '../submitOnce'
import { characters, roughTokens } from '../measure'
import { plural } from '../plural'

const NAME_MAX = 24
const DESC_MAX = 120

export default function PromptEditor({
  prompt,
  categories,
  onSave,
  onCancel,
  refused,
  notice,
  onDelete,
}: {
  prompt: Prompt | null
  categories: string[]
  onSave: (value: Prompt) => Promise<void>
  onCancel: () => void
  refused?: string | null
  notice?: string | null
  onDelete?: (id: number) => void
}) {
  const canDelete = usePageGrantsForTheSession()
  const [name, setName] = useState(prompt?.name ?? '')
  const [confirming, setConfirming] = useState(false)
  const onceSubmit = useSubmitOnce()
  const [category, setCategory] = useState(prompt?.category ?? '')
  const [description, setDescription] = useState(prompt?.description ?? '')
  const [icon, setIcon] = useState(prompt?.icon ?? PROMPT_ICONS[0].id)
  const [body, setBody] = useState(prompt?.body ?? '')
  const [color, setColor] = useState(prompt?.color ?? '')
  const [hexDraft, setHexDraft] = useState('')
  const [favorite, setFavorite] = useState(prompt?.favorite ?? false)

  const chars = characters(body)
  const tokens = roughTokens(body)
  const ready = name.trim().length > 0 && body.trim().length > 0

  function submit() {
    if (!ready) return
    return onSave({
      id: prompt?.id ?? 0,
      name: name.trim(),
      category: category.trim(),
      description: description.trim(),
      icon,
      body,
      color,
      favorite,
      uses: prompt?.uses ?? 0,
    })
  }

  return (
    <div className="editor">
      <div className="editor__head">
        <h3 className="editor__title">{prompt ? 'Edit prompt' : 'New prompt'}</h3>
      </div>

      <div className="editor__body">
        <div className="editor__row">
          <div className="editor__field">
            <label className="editor__label" htmlFor="pe-name">
              Name
            </label>
            <input
              id="pe-name"
              className="field"
              maxLength={NAME_MAX}
              value={name}
              onChange={(event) => setName(event.target.value)}
            />
            <span className="editor__count">
              {name.length}/{NAME_MAX}
            </span>
          </div>

          <div className="editor__field">
            <label className="editor__label" htmlFor="pe-cat">
              Category
            </label>
            <input
              id="pe-cat"
              className="field"
              list="pe-cat-options"
              placeholder="None"
              value={category}
              onChange={(event) => setCategory(event.target.value)}
            />
            <datalist id="pe-cat-options">
              {categories.map((c) => (
                <option key={c} value={c} />
              ))}
            </datalist>
          </div>
        </div>

        <div className="editor__field">
          <label className="editor__label" htmlFor="pe-desc">
            Description
          </label>
          <textarea
            id="pe-desc"
            className="field field--area"
            maxLength={DESC_MAX}
            value={description}
            onChange={(event) => setDescription(event.target.value)}
          />
          <span className="editor__count">
            {description.length}/{DESC_MAX}
          </span>
        </div>

        <div className="editor__field">
          <span className="editor__label">Tile color</span>
          <div className="swatches">
            <button
              type="button"
              className={color === '' ? 'swatch swatch--on' : 'swatch'}
              aria-label="No color"
              aria-pressed={color === ''}
              title="No color"
              onClick={() => {
                setColor('')
                setHexDraft('')
              }}
            >
              <span className="swatch__chip swatch__chip--none">
                <PromptGlyph id={icon} />
              </span>
            </button>

            {PROMPT_COLORS.map((c) => (
              <button
                key={c.id}
                type="button"
                className={color === c.hex ? 'swatch swatch--on' : 'swatch'}
                aria-label={c.label}
                aria-pressed={color === c.hex}
                title={`${c.label} ${c.hex}`}
                onClick={() => {
                  setColor(c.hex)
                  setHexDraft('')
                }}
              >
                <span className="swatch__chip" style={tileStyle(c.hex)}>
                  <PromptGlyph id={icon} />
                </span>
              </button>
            ))}
          </div>

          <div className="hexRow">
            <label className="editor__label" htmlFor="pe-hex">
              Or a hex code
            </label>
            <input
              id="pe-hex"
              className={
                hexDraft && !normalizeHex(hexDraft)
                  ? 'field hexRow__input field--idle'
                  : 'field hexRow__input'
              }
              placeholder="#4A5158"
              spellCheck={false}
              value={hexDraft}
              onChange={(event) => {
                const next = event.target.value
                setHexDraft(next)
                const parsed = normalizeHex(next)
                if (parsed) setColor(parsed)
              }}
            />
            <span className="editor__count">
              {hexDraft && !normalizeHex(hexDraft)
                ? 'Needs three or six hex digits'
                : color || 'No color'}
            </span>
          </div>
        </div>

        <div className="editor__field">
          <span className="editor__label">Icon</span>
          <div className="iconPick">
            {ICON_GROUPS.map((group) => (
              <div key={group} className="iconPick__group">
                <span className="iconPick__groupName">{group}</span>
                <div className="iconPick__grid">
                  {PROMPT_ICONS.filter((i) => i.group === group).map((i) => (
                    <button
                      key={i.id}
                      type="button"
                      className={i.id === icon ? 'iconOpt iconOpt--on' : 'iconOpt'}
                      aria-label={i.label}
                      aria-pressed={i.id === icon}
                      title={i.label}
                      onClick={() => setIcon(i.id)}
                    >
                      <PromptGlyph id={i.id} />
                    </button>
                  ))}
                </div>
              </div>
            ))}
          </div>
        </div>

        <div className="editor__field">
          <label className="editor__label" htmlFor="pe-body">
            Prompt text
          </label>
          <textarea
            id="pe-body"
            className="field field--body"
            placeholder="Inserted into the composer"
            value={body}
            onChange={(event) => setBody(event.target.value)}
          />
          <span className="editor__count">
            {plural(chars, 'character')}, roughly {plural(tokens, 'token')}
          </span>
        </div>

        <label className="editor__check">
          <input
            type="checkbox"
            checked={favorite}
            onChange={(event) => setFavorite(event.target.checked)}
          />
          <span>Favorite</span>
        </label>
      </div>

      <div className="editor__foot">
        {notice ? <p className="hint">{notice}</p> : null}
        {refused ? <p className="hint" role="alert">{refused}</p> : null}
        <div className="editor__actions">
          <PageActionButton
            type="button"
            className="btn btn--save"
            disabled={!ready}
            onClick={onceSubmit(submit)}
          >
            {prompt ? 'Save changes' : 'Create prompt'}
          </PageActionButton>
          <button type="button" className="btn btn--cancel" onClick={onCancel}>
            Cancel
          </button>
        </div>

        {prompt && onDelete && canDelete ? (
          <button
            type="button"
            className="btn btn--danger"
            onClick={() => setConfirming(true)}
          >
            Delete
          </button>
        ) : null}
      </div>

      {confirming && prompt && onDelete && canDelete ? (
        <ConfirmAction
          needed="admin"
          title={`Delete ${prompt.name}?`}
          body={
            'Removes the prompt. It cannot be undone.'
          }
          confirmLabel="Delete it"
          onConfirm={() => {
            setConfirming(false)
            onDelete(prompt.id)
          }}
          onCancel={() => setConfirming(false)}
        />
      ) : null}
    </div>
  )
}
