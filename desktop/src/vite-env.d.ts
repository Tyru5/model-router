/// <reference types="vite/client" />

declare module "*?url" {
  const src: string;
  export default src;
}

declare module "*?url&no-inline" {
  const src: string;
  export default src;
}
