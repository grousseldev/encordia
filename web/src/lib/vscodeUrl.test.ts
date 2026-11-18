import { describe, expect, it } from 'vitest'
import { vscodeUrl } from './vscodeUrl'

describe('vscodeUrl', () => {
  it('keeps a plain absolute path as is', () => {
    expect(vscodeUrl('/Users/demo/code/my-app')).toBe('vscode://file/Users/demo/code/my-app')
  })

  it('encodes spaces, #, ?, %, apostrophes and unicode, and keeps the slashes', () => {
    expect(vscodeUrl('/Users/demo/Library/Application Support/a#b?c%d')).toBe(
      'vscode://file/Users/demo/Library/Application%20Support/a%23b%3Fc%25d',
    )
    expect(vscodeUrl("/Users/o'neil/café")).toBe('vscode://file/Users/o%27neil/caf%C3%A9')
  })
})
