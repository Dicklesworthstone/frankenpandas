// Serves out/ (see wrangler.jsonc). www redirects to the apex, and engines get the wasm content
// type so browsers can compile them while they download.
export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (url.hostname === "www.frankenpandas.com") {
      url.hostname = "frankenpandas.com";
      return Response.redirect(url.toString(), 308);
    }
    const response = await env.ASSETS.fetch(request);
    if (url.pathname.endsWith(".wasm") && response.ok) {
      const headers = new Headers(response.headers);
      headers.set("Content-Type", "application/wasm");
      return new Response(response.body, { status: response.status, headers });
    }
    return response;
  },
};
