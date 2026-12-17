import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { createMockApiPlugin } from "./src/mock/mockMiddleware";

export default defineConfig(({ command }) => {
  const apiProxy = process.env.VITE_API_PROXY;
  // Enable the local mock middleware during `vite dev` unless a real backend proxy URL is given.
  const useMock = command === "serve" && !apiProxy && process.env.VITEST !== "true";

  return {
    plugins: [react(), tailwindcss(), ...(useMock ? [createMockApiPlugin()] : [])],
    server: {
      port: 5173,
      ...(apiProxy
        ? {
            proxy: {
              "/api": {
                target: apiProxy,
                changeOrigin: true,
              },
              "/healthz": {
                target: apiProxy,
                changeOrigin: true,
              },
            },
          }
        : {}),
    },
    build: {
      outDir: "dist",
      emptyOutDir: true,
      sourcemap: false,
    },
    test: {
      environment: "jsdom",
      globals: true,
      setupFiles: ["./src/test/setup.ts"],
      css: false,
    },
  };
});
