import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { IncludesBody } from '../bindings/IncludesBody'
import { ProjectIncludes, type IncludesState } from './ProjectIncludes'

function render(body: IncludesBody | null, state: Partial<IncludesState> = {}) {
  return renderToStaticMarkup(
    <ProjectIncludes
      body={body}
      error={null}
      fetching={false}
      fetchError={null}
      onFetch={() => {}}
      {...state}
    />,
  )
}

const shared = {
  name: 'shared',
  repository: 'git@example.com:team/shared.git',
  ref: 'main',
  state: 'not_fetched' as const,
  commit: null,
  error: null,
}

describe('ProjectIncludes', () => {
  it('shows an Include never fetched as "not fetched", with the Fetch includes button', () => {
    const markup = render({ includes: [shared], errors: [] })

    expect(markup).toContain('>shared<')
    expect(markup).toContain('git@example.com:team/shared.git')
    expect(markup).toContain('not fetched')
    expect(markup).toContain('Fetch includes')
  })

  it('shows the first 7 characters of the cached commit', () => {
    const markup = render({
      includes: [{ ...shared, state: 'fetched', commit: 'abcdef0123456789' }],
      errors: [],
    })

    expect(markup).toContain('abcdef0')
    expect(markup).not.toContain('abcdef01')
    expect(markup).not.toContain('not fetched')
  })

  it('keeps the other Includes visible when one failed, with its message', () => {
    const markup = render({
      includes: [
        { ...shared, name: 'broken', error: 'repository not found' },
        { ...shared, name: 'good', state: 'fetched', commit: '1234567890' },
      ],
      errors: [],
    })

    expect(markup).toContain('repository not found')
    expect(markup).toContain('>good<')
    expect(markup).toContain('1234567')
  })

  it('disables the button while fetching', () => {
    const markup = render({ includes: [shared], errors: [] }, { fetching: true })

    expect(markup).toContain('Fetching…')
    expect(markup).toContain('disabled')
  })

  it('shows no section for a project without includes.yaml, or while loading', () => {
    expect(render({ includes: [], errors: [] })).toBe('')
    expect(render(null)).toBe('')
  })

  it('lists the errors of an invalid includes.yaml', () => {
    const markup = render({
      includes: [],
      errors: [{ line: 3, message: 'unknown key `reff`' }],
    })

    expect(markup).toContain('invalid · 1 error')
    expect(markup).toContain('unknown key')
  })
})
