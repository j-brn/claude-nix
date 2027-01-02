// Offline test of the claude-agent-view mod: node claude-agent-view.test.mjs <path to register.js>
import assert from 'node:assert/strict'
import test from 'node:test'
import { pathToFileURL } from 'node:url'

const url = pathToFileURL(process.argv[2])
let loads = 0

// Each call loads the module anew, as each Claude process does.
const load = async ({ env = { CLAUDE_TASK_OUT: '/out' }, write = async () => {}, disk = {} } = {}) => {
  const { register } = await import(`${url}?${loads++}`)
  const hooks = []
  register((name, match, hook) => hooks.push({ name, match, hook }))
  assert.deepEqual(
    hooks.map(({ name, match }) => [name, match]),
    [['ui.render', { component: 'AbovePrompt' }]],
  )

  const writes = []
  const $ = {
    env: { get: async (name) => env[name] },
    fs: {
      write: async (path, text) => {
        writes.push([path, text])
        await write(writes.length)
        disk.view = text
      },
      read: async (path) => {
        assert.equal(path, '/out/view')
        if (disk.view === undefined) throw new Error('ENOENT')
        return disk.view
      },
    },
  }
  const render = async (view) => {
    const e = { component: 'AbovePrompt', props: { view } }
    const drawn = {}
    const sent = []
    const next = async (arg) => {
      sent.push(arg)
      return drawn
    }
    assert.equal(await hooks[0].hook($, e, next), drawn)
    assert.equal(sent.length, 1)
    assert.equal(sent[0], e)
  }

  return { writes, render }
}

const main = {}
const scrolled = { isScrolledBack: true }
const agent = (agentId) => ({ agentId, isScrolledBack: false })
const file = (...views) => views.map((view) => ['/out/view', view])

test('each switch between the main transcript and an agent is written once', async () => {
  const { writes, render } = await load()
  for (const view of [main, main, scrolled, agent('a1'), agent('a1'), agent('b2'), main, scrolled]) await render(view)
  assert.deepEqual(writes, file('main', 'agent', 'main'))
})

test('nothing is written without a task directory or in a session started by another one', async () => {
  for (const env of [{}, { CLAUDE_TASK_OUT: '' }, { CLAUDE_TASK_OUT: '/out', CLAUDE_CODE_CHILD_SESSION: '1' }]) {
    const { writes, render } = await load({ env })
    await render(main)
    await render(agent('a1'))
    assert.deepEqual(writes, [])
  }
})

test('a session of the agents screen keeps background in the file, whatever its view is', async () => {
  const disk = {}
  const { writes, render } = await load({ env: { CLAUDE_TASK_OUT: '/out', CLAUDE_CODE_SESSION_KIND: 'bg' }, disk })
  for (const view of [main, agent('a1'), main]) await render(view)
  assert.deepEqual(writes, file('background'))

  disk.view = 'main'
  for (const view of [main, main]) await render(view)
  assert.deepEqual(writes, file('background', 'background'))
})

test('only the first write of a session replaces the background of another one', async () => {
  const disk = { view: 'background' }
  const { writes, render } = await load({ disk })
  await render(main)
  assert.equal(disk.view, 'main')

  disk.view = 'background'
  for (const view of [agent('a1'), main, agent('a1')]) await render(view)
  assert.deepEqual(writes, file('main'))
})

test('a render without a view writes nothing', async () => {
  const { writes, render } = await load()
  await render(undefined)
  assert.deepEqual(writes, [])
})

test('a failed write is tried again at the next render', async () => {
  const { writes, render } = await load({
    write: async (count) => {
      if (count === 2) throw new Error('ENOSPC')
    },
  })
  await render(main)
  await render(agent('a1'))
  await render(agent('a1'))
  await render(agent('a1'))
  assert.deepEqual(writes, file('main', 'agent', 'agent'))
})

test('after a failed write the view before it is written again', async () => {
  const { writes, render } = await load({
    write: async (count) => {
      if (count === 2) throw new Error('ENOSPC')
    },
  })
  for (const view of [main, agent('a1'), main, main]) await render(view)
  assert.deepEqual(writes, file('main', 'agent', 'main'))
})

test('a retry of the first write leaves the background of another session', async () => {
  const disk = {}
  const { writes, render } = await load({
    disk,
    write: async () => {
      disk.view = 'background'
      throw new Error('ENOSPC')
    },
  })
  for (const view of [main, main]) await render(view)
  assert.deepEqual(writes, file('main'))
  assert.equal(disk.view, 'background')
})

test('a file that cannot be read is written', async () => {
  const { writes, render } = await load({
    write: async (count) => {
      if (count === 1) throw new Error('ENOSPC')
    },
  })
  for (const view of [main, main, main]) await render(view)
  assert.deepEqual(writes, file('main', 'main'))
})

test('renders during a write start no second one, and the last view is written last', async () => {
  const releases = []
  const { writes, render } = await load({ write: () => new Promise((resolve) => releases.push(resolve)) })
  const settle = () => new Promise((resolve) => setImmediate(resolve))

  const first = render(main)
  await settle()
  await render(agent('a1'))
  await render(main)
  await render(agent('b2'))
  assert.deepEqual(writes, file('main'))

  releases[0]()
  await settle()
  assert.deepEqual(writes, file('main', 'agent'))

  await render(main)
  releases[1]()
  await settle()
  releases[2]()
  await first
  assert.deepEqual(writes, file('main', 'agent', 'main'))
})
