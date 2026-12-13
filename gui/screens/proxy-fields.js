import {h} from "../dom.js";
import {field, input, optional, secretInput, wholeProblem, whole, choice} from "../form.js";

export const KIND = {http: "HTTP", socks4: "SOCKS4", socks5: "SOCKS5", flaresolverr: "FlareSolverr"};
export const KIND_MEANS = {
  http: "Plain sites' requests go to it whole; HTTPS sites through a tunnel (CONNECT).",
  socks4: "dredgr looks up the sites' addresses (IPv4 only).",
  socks5: "The proxy looks up the sites' addresses.",
  flaresolverr: "Solves the bot checks (Cloudflare's, DDoS-Guard's) that stop an indexer's request; the indexer reaches its site as it would without it.",
};

function hostProblem(v) {
  if (!v) return "Enter the proxy's host: a name or an IP address.";
  if (/^[a-z][a-z0-9+.-]*:\/\//i.test(v)) return "Leave the scheme (http://) out: the protocol says it.";
  if (/[\s/?#@]/.test(v)) return "Only the name or address: no spaces, path or user name.";
  if (/^[^:[\]]+:\d*$/.test(v)) return "Put the port in Port, not after the host.";
  return null;
}

/**
 * The protocol, host, port, user name and password fields (ids `<id>-…`) of a proxy as `x` (or
 * null) has them, the password hidden for SOCKS4: {kinds, kind(), host, where (host and port), user,
 * pass, passCheck, checks, input()}. `own`: an indexer proxy's (host and port required).
 */
export function endpoint(id, x, own) {
  const kinds = h("fieldset", {class: "field multi"}, h("legend", {class: "label"}, "Protocol"),
    ["http", "socks5", "socks4"].map(k => choice({type: "radio", name: `${id}-kind`, id: `${id}-kind-${k}`, value: k, checked: k === (x?.kind || "http")}, KIND[k], KIND_MEANS[k])));
  const kind = () => kinds.querySelector("input:checked").value;
  const host = field(`${id}-host`, "Host", input(`${id}-host`, {class: "input mono", required: own, value: x?.host ?? "", placeholder: "e.g. proxy.example.org"}),
    "A name or an IP address, without a scheme or port.");
  const port = field(`${id}-port`, "Port", input(`${id}-port`, {class: own ? "input mono px-port" : "input mono", inputmode: "numeric", required: own, value: x?.port ?? ""}), null);
  const user = field(`${id}-user`, optional("User name"), input(`${id}-user`, {class: "input mono", value: x?.username ?? ""}), null);
  const s = secretInput(`${id}-pass`, "password", x?.passwordSet ? {placeholder: "Saved: type to replace it"} : {});
  const pass = field(`${id}-pass`, x?.passwordSet ? [optional("Password"), " ", h("span", {class: "tag secret-state"}, "Set")] : optional("Password"),
    s.control, x?.passwordSet ? "Leave it empty to keep the saved one; a new user name needs its password typed again." : "It goes with the user name; SOCKS5 takes both or neither.", s.row);
  // SOCKS4 takes no password.
  const shown = () => { pass.box.hidden = kind() === "socks4"; };
  shown();
  kinds.addEventListener("change", shown);
  const passCheck = () => {
    const k = kind(), u = user.control.value.trim(), w = s.control.value;
    const kept = x?.passwordSet && u === x.username;
    if (k === "socks4" || !w && !(k === "socks5" && u && !kept)) return null;
    return w && !u ? "Enter the user name this password goes with." : !w ? "SOCKS5 needs the password with the user name." : null;
  };
  return {kinds, kind, host, where: h("div", {class: own ? "px-where" : "set-where"}, host.box, port.box), user, pass, passCheck,
    checks: [[host, () => hostProblem(host.control.value.trim())],
      [port, () => !port.control.value.trim() ? "Enter the proxy's port." : wholeProblem(port.control.value, 1, 65535)],
      [user, () => kind() === "http" && user.control.value.includes(":") ? "An HTTP proxy's user name cannot hold “:”." : null], [pass, passCheck]],
    input: () => {
      const k = kind();
      const v = {kind: k, host: host.control.value.trim().replace(/^\[(.*)\]$/, "$1"), port: whole(port.control.value), username: user.control.value.trim()};
      if (k !== "socks4" && s.control.value) v.password = s.control.value;
      if (k === "socks4" && x?.passwordSet) v.password = "";
      return v;
    }};
}
