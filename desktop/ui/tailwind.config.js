/** @type {import('tailwindcss').Config} */
export default {
  darkMode: "class",
  content: ["./index.html", "./src/**/*.{ts,tsx}"],
  theme: {
    extend: {
      colors: {
        // Base surface stays #0B0E14 so it matches the native Tauri window
        // background colour (no white/colour flash on WebView spawn).
        obsidian: {
          950: "#0B0E14",
          900: "#0E121A",
          850: "#131823",
          800: "#1A202E",
          750: "#222A3B",
        },
        // Continuity / HyperOS accent family
        continuity: {
          blue: "#0A84FF",
          teal: "#40C8E0",
          green: "#30D158",
          amber: "#FFB340",
          red: "#FF453A",
          violet: "#BF5AF2",
        },
      },
      fontFamily: {
        sans: [
          "-apple-system",
          "BlinkMacSystemFont",
          "SF Pro Text",
          "Segoe UI Variable Text",
          "Segoe UI",
          "Inter",
          "system-ui",
          "sans-serif",
        ],
        display: [
          "-apple-system",
          "BlinkMacSystemFont",
          "SF Pro Display",
          "Segoe UI Variable Display",
          "Segoe UI",
          "Inter",
          "system-ui",
          "sans-serif",
        ],
        mono: [
          "SF Mono",
          "Cascadia Code",
          "JetBrains Mono",
          "Consolas",
          "ui-monospace",
          "SFMono-Regular",
          "monospace",
        ],
      },
      boxShadow: {
        glass:
          "inset 0 1px 0 0 rgba(255,255,255,0.06), 0 1px 2px rgba(0,0,0,0.25), 0 8px 24px -12px rgba(0,0,0,0.55)",
        "glass-lg":
          "inset 0 1px 0 0 rgba(255,255,255,0.08), 0 2px 6px rgba(0,0,0,0.3), 0 24px 60px -20px rgba(0,0,0,0.7)",
        "glow-blue": "0 0 0 1px rgba(10,132,255,0.35), 0 8px 24px -8px rgba(10,132,255,0.45)",
        "glow-green": "0 0 12px rgba(48,209,88,0.55)",
      },
      transitionTimingFunction: {
        apple: "cubic-bezier(0.32, 0.72, 0, 1)",
        spring: "cubic-bezier(0.34, 1.56, 0.64, 1)",
      },
      keyframes: {
        "view-in": {
          "0%": { opacity: "0", transform: "translateY(6px) scale(0.995)" },
          "100%": { opacity: "1", transform: "none" },
        },
        "fade-in": {
          "0%": { opacity: "0" },
          "100%": { opacity: "1" },
        },
        "scale-in": {
          "0%": { opacity: "0", transform: "scale(0.94)" },
          "100%": { opacity: "1", transform: "scale(1)" },
        },
        "toast-in": {
          "0%": { opacity: "0", transform: "translateY(10px) scale(0.96)" },
          "100%": { opacity: "1", transform: "translateY(0) scale(1)" },
        },
        "slide-down": {
          "0%": { opacity: "0", transform: "translateY(-8px)" },
          "100%": { opacity: "1", transform: "translateY(0)" },
        },
        breathe: {
          "0%, 100%": { opacity: "0.55", transform: "scale(1)" },
          "50%": { opacity: "0.15", transform: "scale(1.9)" },
        },
        "halo-spin": {
          "0%": { transform: "rotate(0deg)" },
          "100%": { transform: "rotate(360deg)" },
        },
      },
      animation: {
        "view-in": "view-in 320ms cubic-bezier(0.32, 0.72, 0, 1) backwards",
        "fade-in": "fade-in 200ms ease-out both",
        "scale-in": "scale-in 260ms cubic-bezier(0.32, 0.72, 0, 1) both",
        "toast-in": "toast-in 300ms cubic-bezier(0.34, 1.56, 0.64, 1) both",
        "slide-down": "slide-down 280ms cubic-bezier(0.32, 0.72, 0, 1) both",
        breathe: "breathe 2.4s ease-in-out infinite",
        "halo-spin": "halo-spin 8s linear infinite",
      },
    },
  },
  plugins: [],
};
