import { describe, expect, it } from 'vitest'
import { cdCommand } from './cdCommand'

const MACOS_WORKTREE = '/Users/demo/Library/Application Support/vibetrace/workflow-worktrees/1/20261104-101500-a1b2'
const EVERY_ALLOWED = '/abcdefghijklmnopqrstuvwxyz/ABCDEFGHIJKLMNOPQRSTUVWXYZ/0123456789/._-+@%:,='

describe('cdCommand', () => {
  it('leaves a simple path bare', () => {
    expect(cdCommand('/Users/demo/code/my-app')).toBe('cd /Users/demo/code/my-app')
  })

  it('leaves a path made of every allowed character bare', () => {
    const path = EVERY_ALLOWED
    expect(cdCommand(path)).toBe(`cd ${path}`)
  })

  it('puts the path of a macOS Workflow worktree, which has a space, in single quotes', () => {
    expect(cdCommand(MACOS_WORKTREE)).toBe(
      "cd '/Users/demo/Library/Application Support/vibetrace/workflow-worktrees/1/20261104-101500-a1b2'",
    )
  })

  it("writes an apostrophe as '\\''", () => {
    expect(cdCommand("/Users/o'neil/app")).toBe("cd '/Users/o'\\''neil/app'")
  })

  it('puts a path with a tilde, a dollar or a bang in single quotes', () => {
    expect(cdCommand('~/app')).toBe("cd '~/app'")
    expect(cdCommand('/tmp/$HOME')).toBe("cd '/tmp/$HOME'")
    expect(cdCommand('/tmp/hey!')).toBe("cd '/tmp/hey!'")
  })

  it('keeps a newline literal inside the single quotes', () => {
    expect(cdCommand('/tmp/a\nb')).toBe("cd '/tmp/a\nb'")
  })

  it('puts a path with non-ASCII characters in single quotes', () => {
    expect(cdCommand('/Users/demo/café')).toBe("cd '/Users/demo/café'")
    expect(cdCommand('/Users/demo/日本')).toBe("cd '/Users/demo/日本'")
  })

  it('quotes an empty path', () => {
    expect(cdCommand('')).toBe("cd ''")
  })

  it('never ends with a newline nor holds a double dash', () => {
    const paths = [
      '/Users/demo/code/my-app',
      EVERY_ALLOWED,
      MACOS_WORKTREE,
      "/Users/o'neil/app",
      '~/app',
      '/tmp/$HOME',
      '/tmp/hey!',
      '/tmp/a\nb',
      '/tmp/a\n',
      '/Users/demo/café',
      '/Users/demo/日本',
      '',
    ]
    for (const path of paths) {
      const command = cdCommand(path)
      expect(command.endsWith('\n')).toBe(false)
      expect(command).not.toContain('--')
    }
  })
})
