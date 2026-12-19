// Flat config (ESLint 9, specs/0095). Same rules as the former .eslintrc.json:
// no-unused-vars / no-unescaped-entities / prefer-const are errors (spec 0005);
// no-explicit-any stays "warn" (catch bindings, dynamic store records, `as any` casts
// whose safe type is non-obvious; tracked in specs/0005-lint-cleanup.md).
import nextVitals from 'eslint-config-next/core-web-vitals';
import nextTs from 'eslint-config-next/typescript';

const config = [
  ...nextVitals,
  ...nextTs,
  {
    ignores: ['out/**', '.next/**', 'src-tauri/**', 'node_modules/**', 'next-env.d.ts'],
  },
  {
    rules: {
      '@typescript-eslint/no-unused-vars': [
        'error',
        {
          argsIgnorePattern: '^_',
          varsIgnorePattern: '^_',
          caughtErrorsIgnorePattern: '^_',
          destructuredArrayIgnorePattern: '^_',
        },
      ],
      '@typescript-eslint/no-explicit-any': 'warn',
      'react/no-unescaped-entities': 'error',
      'prefer-const': 'error',
      // eslint-plugin-react-hooks 7 (with eslint-config-next 16) adds React Compiler checks
      // that flag existing code (specs/0095 Results). Warnings, not errors, until a project
      // decides to adopt the compiler; this upgrade does not change component code for them.
      'react-hooks/set-state-in-effect': 'warn',
      'react-hooks/refs': 'warn',
      'react-hooks/immutability': 'warn',
      'react-hooks/purity': 'warn',
      'react-hooks/preserve-manual-memoization': 'warn',
    },
  },
];

export default config;
