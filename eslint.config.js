const js = require('@eslint/js')
const globals = require('globals')

const namespaces = Object.fromEntries('G T L S F M S2 J N AP'.split(' ').map((name) => [name, 'readonly']))
module.exports = [
  { ignores: ['deps/**', '**/target/**', 'auth-cache/**', 'spectator/relay/**', 'spectator/data/**', 'shots/**'] },
  js.configs.recommended,
  {
    languageOptions: { sourceType: 'commonjs', globals: { ...globals.node, ...namespaces } },
    rules: {
      'no-empty': ['error', { allowEmptyCatch: true }],
      'no-unused-vars': ['error', { args: 'after-used', argsIgnorePattern: '^_', caughtErrors: 'none' }]
    }
  },
  {
    files: ['scripts/job-*.js', 'examples/**/*.js'],
    // The control API compiles these files as async function bodies. Keep source line numbers.
    processor: {
      preprocess: (source) => [`(async () => {\n${source}\n})`],
      postprocess: ([messages]) =>
        messages.map((message) => ({
          ...message,
          line: message.line - 1,
          ...(message.endLine ? { endLine: message.endLine - 1 } : {})
        }))
    },
    languageOptions: {
      globals: {
        bot: 'readonly',
        H: 'readonly',
        Vec3: 'readonly',
        mcData: 'readonly',
        goals: 'readonly',
        log: 'readonly',
        sleep: 'readonly'
      }
    }
  }
]
