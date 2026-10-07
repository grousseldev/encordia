import { afterEach, describe, expect, it, vi } from 'vitest'
import { completeStep } from './stepDone'

function stubFetch(response: Response) {
  vi.stubGlobal('fetch', vi.fn().mockResolvedValue(response))
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('completeStep', () => {
  it('lands on the Workflow page, the step selected, once the step is done', async () => {
    stubFetch(new Response(null, { status: 204 }))
    const navigate = vi.fn()

    const result = await completeStep({ workflowId: 7, stepId: 'spec', itemId: null }, navigate)

    expect(result).toEqual({ ok: true })
    expect(navigate).toHaveBeenCalledExactlyOnceWith('/workflows/7?step=spec')
  })

  it('lands on the item panel when the step is a repeated one', async () => {
    const stub = vi.fn().mockResolvedValue(new Response(null, { status: 204 }))
    vi.stubGlobal('fetch', stub)
    const navigate = vi.fn()

    await completeStep({ workflowId: 7, stepId: 'implement', itemId: 't42' }, navigate)

    expect(stub.mock.calls[0][0]).toBe('/api/workflows/7/steps/implement/items/t42/done')
    expect(navigate).toHaveBeenCalledExactlyOnceWith('/workflows/7?step=implement&item=t42')
  })

  it("stays on the Terminal page and returns the server's message on a 409", async () => {
    stubFetch(new Response('the session has no reply yet', { status: 409 }))
    const navigate = vi.fn()

    const result = await completeStep({ workflowId: 7, stepId: 'spec', itemId: null }, navigate)

    expect(result).toEqual({ ok: false, message: 'the session has no reply yet' })
    expect(navigate).not.toHaveBeenCalled()
  })
})
