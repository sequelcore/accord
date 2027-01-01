import { StreamLanguage } from '@codemirror/language'

export const types = new Set(['i32', 'i64', 'u8', 'Bool', 'Text', 'List', 'Bytes', 'Map', 'Set'])

export function accordLanguage(words) {
  const keywords = new Set([...words, 'spec', 'decreases', 'machine', 'invariant', 'event', 'init', 'record', 'capability', 'provider', 'needs', 'bundle', 'bind', 'with'])
  const language = StreamLanguage.define({
    token(stream) {
      if (stream.eatSpace()) return null
      if (stream.match('//')) { stream.skipToEnd(); return 'comment' }
      if (stream.match(/"([^"\\]|\\.)*"?/)) return 'string'
      if (stream.match(/\d+/)) return 'number'
      if (stream.match(/[a-zA-Z_]\w*/)) {
        const word = stream.current()
        if (keywords.has(word)) return 'keyword'
        if (types.has(word) || /^[A-Z]/.test(word)) return 'typeName'
        return 'variableName'
      }
      stream.next()
      return null
    },
  })
  return { language, keywords }
}
