import js from "@eslint/js";
import reactHooks from "eslint-plugin-react-hooks";
import globals from "globals";
import tseslint from "typescript-eslint";

export default tseslint.config(
  // Código gerado (ts-rs e shadcn) fica fora do lint.
  { ignores: ["dist", "src/protocol", "src/components/ui"] },
  js.configs.recommended,
  tseslint.configs.recommended,
  {
    plugins: { "react-hooks": reactHooks },
    rules: reactHooks.configs.recommended.rules,
    languageOptions: { globals: globals.browser },
  },
  // Os scripts rodam no Node, não no navegador.
  { files: ["scripts/**/*.mjs"], languageOptions: { globals: globals.node } },
);
