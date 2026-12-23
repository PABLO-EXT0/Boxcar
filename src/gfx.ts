/** Is there a graphics card worth drawing 3D with? `?view=3d` or `?view=plain` overrides. */
export function wants3D(): boolean {
  const asked = new URLSearchParams(location.search).get("view");
  if (asked) return asked === "3d";
  const gl = document.createElement("canvas").getContext("webgl2", { failIfMajorPerformanceCaveat: true });
  if (!gl) return false;
  const info = gl.getExtension("WEBGL_debug_renderer_info");
  const name = String(gl.getParameter(info ? info.UNMASKED_RENDERER_WEBGL : gl.RENDERER));
  gl.getExtension("WEBGL_lose_context")?.loseContext();
  return !/swiftshader|llvmpipe|softpipe|software|basic render/i.test(name);
}
