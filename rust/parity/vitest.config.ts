import { defineConfig } from "vitest/config";
export default defineConfig({ test: { include: ["record.test.ts"], root: new URL(".", import.meta.url).pathname } });
