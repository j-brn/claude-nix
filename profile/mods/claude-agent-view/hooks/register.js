let shown
let written
let tried = false
let writing = false

const save = async ($) => {
  if (writing || written === shown) return
  writing = true

  try {
    const out = await $.env.get('CLAUDE_TASK_OUT')
    // A Claude that this session started inherits the directory but draws another screen.
    if (!out || (await $.env.get('CLAUDE_CODE_CHILD_SESSION'))) return

    const file = `${out}/view`
    const inBackground = async () => (await $.fs.read(file).catch(() => '')) === 'background'

    // The sessions of the agents screen share the directory, and none knows which of them is on the screen.
    // Each render looks again, since a foreground process can still write late.
    if (await $.env.get('CLAUDE_CODE_SESSION_KIND')) {
      if (!(await inBackground())) await $.fs.write(file, 'background')
      return
    }

    while (written !== shown) {
      const view = shown
      written = undefined

      // A process outlives the switch to the agents screen; only the first write of a new one may end it.
      if (!tried || !(await inBackground())) {
        tried = true
        await $.fs.write(file, view)
      }
      written = view
    }
  } catch {
    // After a failed write the file may still hold the view before it, so the next render tries again.
  } finally {
    writing = false
  }
}

export const register = (on) => {
  on('ui.render', { component: 'AbovePrompt' }, async ($, e, next) => {
    if (!e.props.view) return next(e)

    shown = e.props.view.agentId ? 'agent' : 'main'

    const [drawn] = await Promise.all([next(e), save($)])

    return drawn
  })
}
