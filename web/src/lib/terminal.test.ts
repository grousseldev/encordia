import { describe, expect, it } from 'vitest'
import { sessionRow } from '../test-data'
import {
  isTerminalSource,
  modelSuggestions,
  parseControlMessage,
  reconnectDelay,
  resizeMessage,
  sourceLabel,
  TERMINAL_SOURCES,
  terminalSocketUrl,
  terminalStateLabel,
  terminalTheme,
} from './terminal'

describe('sourceLabel', () => {
  it('names each of the three Sources, whichever of its two names the API gives', () => {
    expect(sourceLabel('claude-code')).toBe('Claude Code')
    expect(sourceLabel('omp')).toBe('oh-my-pi')
    expect(sourceLabel('oh-my-pi')).toBe('oh-my-pi')
    expect(sourceLabel('opencode')).toBe('OpenCode')
    expect(sourceLabel('copilot')).toBe('Copilot CLI')
  })

  it('shows a Source it does not know as it is', () => {
    expect(sourceLabel('hologram')).toBe('hologram')
  })
})

describe('TERMINAL_SOURCES', () => {
  it('offers Claude Code, oh-my-pi, OpenCode, then Copilot CLI', () => {
    expect(TERMINAL_SOURCES).toEqual([
      { value: 'claude-code', label: 'Claude Code' },
      { value: 'omp', label: 'oh-my-pi' },
      { value: 'opencode', label: 'OpenCode' },
      { value: 'copilot', label: 'Copilot CLI' },
    ])
  })
})

describe('isTerminalSource', () => {
  it('accepts the four Sources a Terminal can run and nothing else', () => {
    for (const source of ['claude-code', 'omp', 'opencode', 'copilot']) {
      expect(isTerminalSource(source)).toBe(true)
    }
    expect(isTerminalSource('oh-my-pi')).toBe(false)
    expect(isTerminalSource('hologram')).toBe(false)
  })
})

describe('terminalStateLabel', () => {
  it('says running while the Source runs', () => {
    expect(terminalStateLabel({ state: 'running', exit_code: null })).toBe('running')
  })

  it('gives the exit code of an exited Terminal, zero included', () => {
    expect(terminalStateLabel({ state: 'exited', exit_code: 3 })).toBe('exited (code 3)')
    expect(terminalStateLabel({ state: 'exited', exit_code: 0 })).toBe('exited (code 0)')
  })

  it('says killed for an exit with no code (a signal ended the Source)', () => {
    expect(terminalStateLabel({ state: 'exited', exit_code: null })).toBe('killed')
  })
})

describe('parseControlMessage', () => {
  it('reads an exit message with its code', () => {
    expect(parseControlMessage('{"type":"exit","exit_code":3}')).toEqual({
      type: 'exit',
      exitCode: 3,
    })
  })

  it('reads an exit message with no code', () => {
    expect(parseControlMessage('{"type":"exit","exit_code":null}')).toEqual({
      type: 'exit',
      exitCode: null,
    })
  })

  it('ignores anything else, as the server does for the messages it does not know', () => {
    for (const text of ['', 'not json', '{"type":"other"}', '{"exit_code":3}', '[]', 'null']) {
      expect(parseControlMessage(text)).toBeNull()
    }
  })
})

describe('resizeMessage', () => {
  it('is the resize control message the server expects', () => {
    expect(JSON.parse(resizeMessage(100, 30))).toEqual({ type: 'resize', cols: 100, rows: 30 })
  })
})

describe('reconnectDelay', () => {
  it('starts short and grows with every failed attempt', () => {
    expect(reconnectDelay(0)).toBeLessThanOrEqual(1000)
    expect(reconnectDelay(1)).toBeGreaterThan(reconnectDelay(0))
    expect(reconnectDelay(2)).toBeGreaterThan(reconnectDelay(1))
  })

  it('stops growing past a few seconds', () => {
    expect(reconnectDelay(50)).toBeLessThanOrEqual(10_000)
    expect(reconnectDelay(50)).toBe(reconnectDelay(51))
  })
})

describe('terminalSocketUrl', () => {
  it('follows the page: ws on http, wss on https', () => {
    expect(terminalSocketUrl('t1', { protocol: 'http:', host: 'localhost:4317' })).toBe(
      'ws://localhost:4317/api/terminals/t1/ws',
    )
    expect(terminalSocketUrl('t1', { protocol: 'https:', host: 'example.test' })).toBe(
      'wss://example.test/api/terminals/t1/ws',
    )
  })

  it('percent-encodes the id', () => {
    expect(terminalSocketUrl('a/b', { protocol: 'http:', host: 'h' })).toBe(
      'ws://h/api/terminals/a%2Fb/ws',
    )
  })
})

describe('modelSuggestions', () => {
  const rows = [
    sessionRow({ source: 'claude-code', main_agent_model: 'claude-opus-5-5' }),
    sessionRow({ source: 'omp', main_agent_model: 'anthropic/claude-sonnet-4-5' }),
    sessionRow({ source: 'claude-code', main_agent_model: 'claude-opus-5-5' }),
    sessionRow({ source: 'claude-code', main_agent_model: null }),
    sessionRow({ source: 'claude-code', main_agent_model: 'claude-haiku-4-5' }),
    sessionRow({ source: 'omp', main_agent_model: 'gpt-5' }),
  ]

  it("lists each Source's distinct models, most recent session first", () => {
    expect(modelSuggestions(rows, 'claude-code')).toEqual(['claude-opus-5-5', 'claude-haiku-4-5'])
    expect(modelSuggestions(rows, 'omp')).toEqual(['anthropic/claude-sonnet-4-5', 'gpt-5'])
  })

  it('has nothing for a Source with no session', () => {
    expect(modelSuggestions([], 'omp')).toEqual([])
  })

  it('gives OpenCode its models as provider/model, most recent session first', () => {
    const opencode = [
      sessionRow({
        source: 'opencode',
        main_agent_model: 'claude-sonnet-5-5',
        main_agent_provider: 'anthropic',
      }),
      sessionRow({ source: 'opencode', main_agent_model: 'gpt-5-mini', main_agent_provider: 'openai' }),
      sessionRow({
        source: 'opencode',
        main_agent_model: 'claude-sonnet-5-5',
        main_agent_provider: 'anthropic',
      }),
      sessionRow({ source: 'opencode', main_agent_model: 'gpt-5', main_agent_provider: null }),
      sessionRow({ source: 'opencode', main_agent_model: null, main_agent_provider: 'openai' }),
    ]

    expect(modelSuggestions(opencode, 'opencode')).toEqual([
      'anthropic/claude-sonnet-5-5',
      'openai/gpt-5-mini',
    ])
  })

  it('keeps the model id alone for the other Sources, whatever their provider', () => {
    const withProvider = [
      sessionRow({
        source: 'claude-code',
        main_agent_model: 'claude-opus-5-5',
        main_agent_provider: 'anthropic',
      }),
      sessionRow({ source: 'omp', main_agent_model: 'gpt-5', main_agent_provider: 'openai' }),
    ]

    expect(modelSuggestions(withProvider, 'claude-code')).toEqual(['claude-opus-5-5'])
    expect(modelSuggestions(withProvider, 'omp')).toEqual(['gpt-5'])
  })

  it('gives Copilot CLI its models without a provider prefix, auto left to the user', () => {
    const copilot = [
      sessionRow({ source: 'copilot', main_agent_model: 'gpt-5.2', main_agent_provider: 'openai' }),
      sessionRow({
        source: 'copilot',
        main_agent_model: 'claude-sonnet-4.5',
        main_agent_provider: 'anthropic',
      }),
      sessionRow({ source: 'copilot', main_agent_model: 'gpt-5.2', main_agent_provider: 'openai' }),
      sessionRow({ source: 'copilot', main_agent_model: null, main_agent_provider: null }),
    ]

    expect(modelSuggestions(copilot, 'copilot')).toEqual(['gpt-5.2', 'claude-sonnet-4.5'])
  })
})

describe('terminalTheme', () => {
  const tokens: Record<string, string> = {
    '--color-canvas': ' #0b1020 ',
    '--color-text': '#f8fafc',
    '--color-accent': '#f97316',
  }
  const read = (name: string) => tokens[name] ?? ''

  it('takes the background, foreground, cursor and selection from the tokens', () => {
    expect(terminalTheme(read)).toEqual({
      background: '#0b1020',
      foreground: '#f8fafc',
      cursor: '#f97316',
      cursorAccent: '#0b1020',
      selectionBackground: '#f9731666',
    })
  })

  it('leaves xterm defaults for a token that is missing', () => {
    expect(terminalTheme(() => '')).toEqual({})
  })
})
