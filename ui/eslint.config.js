import js from "@eslint/js";
import globals from "globals";
import reactHooks from "eslint-plugin-react-hooks";
import reactRefresh from "eslint-plugin-react-refresh";
import tseslint from "typescript-eslint";

export default tseslint.config(
  { ignores: ["dist", "playwright-report", "test-results"] },
  {
    extends: [js.configs.recommended, ...tseslint.configs.strict],
    files: ["**/*.{ts,tsx}"],
    languageOptions: {
      ecmaVersion: 2022,
      globals: globals.browser,
    },
    plugins: {
      "react-hooks": reactHooks,
      "react-refresh": reactRefresh,
    },
    rules: {
      ...reactHooks.configs.recommended.rules,
      "react-refresh/only-export-components": ["warn", { allowConstantExport: true }],
      "@typescript-eslint/no-explicit-any": "error",
    },
  },
  {
    // Hand-written modifier labels are wrong on some platform; derive them from the definition.
    files: ["src/**/*.{ts,tsx}"],
    ignores: ["src/lib/shortcuts.ts", "src/**/*.test.{ts,tsx}"],
    rules: {
      "no-restricted-syntax": [
        "error",
        ...["Literal[value=PATTERN]", "TemplateElement[value.raw=PATTERN]", "JSXText[value=PATTERN]"].map(
          (selector) => ({
            selector: selector.replace("PATTERN", "/[⌘⇧⌥⌃]|\\b(Ctrl|Cmd|CmdOrCtrl)\\b/"),
            message:
              "Don't hardcode modifier keys: add the binding to src/lib/shortcuts.json and use shortcutLabel(id).",
          }),
        ),
      ],
    },
  },
);
