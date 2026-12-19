// TypeScript 6 checks side-effect imports (`noUncheckedSideEffectImports` on by default), and
// Next's own types only declare CSS modules. Plain stylesheet imports (`import './globals.css'`,
// BlockNote's and sonner's styles) are bundled by Next, so declare them (specs/0095).
declare module '*.css';
