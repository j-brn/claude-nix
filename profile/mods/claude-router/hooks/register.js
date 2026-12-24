const route = async ($, agent) => {
  const file = await $.env.get('CLAUDE_ROUTES')
  if (!file) throw new Error('CLAUDE_ROUTES is not set')

  const routes = JSON.parse(await $.fs.read(file))

  return Object.hasOwn(routes, agent) ? routes[agent] : undefined
}

export const register = (on) => {
  on('agent.spawn', async ($, e, next) => {
    if (e.resume) return next(e)

    let model

    try {
      const listed = await route($, e.subagentType)
      model = listed?.model

      if (listed && (typeof model !== 'string' || !model)) throw new Error(`the route of ${e.subagentType} has no model`)
    } catch (err) {
      return { deny: `claude-router cannot read the routes named by CLAUDE_ROUTES: ${err.message}` }
    }

    return next(model ? { ...e, model } : e)
  }).catch(($, e, next) => (next.called ? next(e) : { deny: 'claude-router failed to route by CLAUDE_ROUTES' }))

  on('turn.step', async function* ($, e, next) {
    let effort

    if (e.agentId) {
      try {
        const agent = (await $.agent.list()).find((a) => a.id === e.agentId)

        // An agent's own effort is the Agent call's, which outranks the route.
        if (agent && agent.effort == null) effort = (await route($, agent.type))?.effort
      } catch {
        // A routing failure must not stop the agent; it runs at its inherited effort.
      }
    }

    return yield* next(effort ? { ...e, effort } : e)
  })
}
