import { arr, defineFacet, int, local, method, obj, str } from '@earendil-works/chord'
import { traceIn } from '@earendil-works/chord/context'
import type { Harness, Key } from './index.js'

const count = int({ min: 0 })
const counts = obj({
  queued: count,
  opening: count,
  sent: count,
  done: count,
  abandoned: count,
  cancelled: count,
})
const note = obj({
  id: str(), text: str(), channel: str(), name: str(), request: str(),
  updatedRequest: str(), author: str(), revision: int({ min: 1 }),
})

/** A single trusted local host binds the reader. Callers cannot select an identity. */
export const Conversation = local('agent-harness.conversation', {
  version: 1,
  params: {},
  members: {
    counts: method(obj({}), counts),
    search: method(obj({ query: str({ min: 1 }), limit: int({ min: 1, max: 20 }) }), arr(note)),
  },
})

export function conversationFacet(db: Harness, reader: Key) {
  const key = Object.freeze({ ...reader })
  return defineFacet((host) => {
    host.serve(Conversation, () => ({
      counts: (_, context) =>
        traceIn(
          { name: 'harness.turn_counts' },
          (child) => db.run({ op: 'turnCounts', key }, child.abortSignal),
          context,
        ),
      search: ({ query, limit }, context) =>
        traceIn(
          { name: 'harness.memory_search' },
          async (child) => {
            const notes = await db.run({ op: 'searchMemory', key, query, limit }, child.abortSignal)
            return notes.map(({ id, text, channel, name, request, updatedRequest, author, revision }) =>
              ({ id, text, channel, name, request, updatedRequest, author, revision }))
          },
          context,
        ),
    }))
  })
}
