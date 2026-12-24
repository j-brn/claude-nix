// Offline test of the claude-router mod: node claude-router.test.mjs <path to register.js>
import assert from 'node:assert/strict'
import test from 'node:test'
import { pathToFileURL } from 'node:url'

const { register } = await import(pathToFileURL(process.argv[2]))

const hooks = {}
register((name, hook) => {
  hooks[name] = { hook }
  return { catch: (handler) => (hooks[name].catch = handler) }
})

const routes = JSON.stringify({ scout: { model: 'route-model', effort: 'low' } })
const fake = ({ env = { CLAUDE_ROUTES: '/routes.json' }, files = { '/routes.json': routes }, agents = [] } = {}) => ({
  env: { get: async (name) => env[name] },
  fs: {
    read: async (path) => {
      if (!(path in files)) throw new Error(`${path} failed: ENOENT`)
      return files[path]
    },
  },
  agent: { list: async () => (typeof agents === 'function' ? agents() : agents) },
})

// Like the engine: a throwing hook goes to its .catch, and without one it is skipped.
const spawn = async ($, e) => {
  let sent
  const next = async (arg) => {
    next.called = true
    sent = arg
    return { model: arg.model ?? 'default' }
  }
  next.called = false
  const { hook, catch: handler } = hooks['agent.spawn']
  let result
  try {
    result = await hook($, e, next)
  } catch {
    result = handler ? await handler($, e, next) : await next(e)
  }
  return { result, sent }
}

const step = async ($, e) => {
  let sent
  const next = async function* (arg) {
    sent = arg
    yield 'chunk'
    return 'response'
  }
  const chunks = []
  const run = hooks['turn.step'].hook($, e, next)
  let item
  while (!(item = await run.next()).done) chunks.push(item.value)
  assert.deepEqual(chunks, ['chunk'])
  assert.equal(item.value, 'response')
  return sent
}

const event = { subagentType: 'scout', description: 'probe', prompt: 'p' }

test('a listed agent gets the model of its route', async () => {
  const { result, sent } = await spawn(fake(), event)
  assert.deepEqual(sent, { ...event, model: 'route-model' })
  assert.deepEqual(result, { model: 'route-model' })
})

test('an unlisted agent is left alone', async () => {
  const e = { ...event, subagentType: 'code-review:code-reviewer' }
  assert.deepEqual((await spawn(fake(), e)).sent, e)
})

test('a resumed run is left alone', async () => {
  const e = { ...event, resume: { agentId: 'a1' }, model: 'old' }
  assert.deepEqual((await spawn(fake({ files: {} }), e)).sent, e)
})

for (const [name, options] of [
  ['unset CLAUDE_ROUTES', { env: {} }],
  ['empty CLAUDE_ROUTES', { env: { CLAUDE_ROUTES: '' } }],
  ['an unreadable route file', { files: {} }],
  ['a route file that is not JSON', { files: { '/routes.json': '{ scout' } }],
  ['a listed route without a model', { files: { '/routes.json': '{"scout":{"effort":"low"}}' } }],
]) {
  test(`${name} refuses the spawn`, async () => {
    const { result, sent } = await spawn(fake(options), event)
    assert.equal(sent, undefined)
    assert.match(result.deny, /CLAUDE_ROUTES/)
  })
}

test('a hook that throws is refused by its .catch', async () => {
  const { result, sent } = await spawn(fake(), null)
  assert.equal(sent, undefined)
  assert.match(result.deny, /CLAUDE_ROUTES/)
})

const stepEvent = { turnId: 't', index: 0, model: 'm', effort: 'medium', messageCount: 1, agentId: 'a1' }

test('a step of a listed agent without its own effort gets the route effort', async () => {
  for (const own of [{ effort: null }, {}]) {
    const sent = await step(fake({ agents: [{ id: 'a1', type: 'scout', ...own }] }), stepEvent)
    assert.deepEqual(sent, { ...stepEvent, effort: 'low' })
  }
})

for (const [name, options, e] of [
  ['an effort of the Agent call', { agents: [{ id: 'a1', type: 'scout', effort: 'xhigh' }] }, stepEvent],
  ['the main session', { agents: [{ id: 'a1', type: 'scout', effort: null }] }, { ...stepEvent, agentId: undefined }],
  ['an unlisted agent', { agents: [{ id: 'a1', type: 'editor', effort: null }] }, stepEvent],
  ['an unknown agent id', { agents: [] }, stepEvent],
  ['a throwing agent list', { agents: () => { throw new Error('no list') } }, stepEvent],
  ['an unreadable route file', { files: {}, agents: [{ id: 'a1', type: 'scout', effort: null }] }, stepEvent],
  ['unset CLAUDE_ROUTES', { env: {}, agents: [{ id: 'a1', type: 'scout', effort: null }] }, stepEvent],
]) {
  test(`a step passes unchanged for ${name}`, async () => {
    assert.deepEqual(await step(fake(options), e), e)
  })
}
