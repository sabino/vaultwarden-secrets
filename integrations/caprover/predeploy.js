// Rendered by the operator with JSON-encoded literals. No shell or secrets in the hook.
const net = require("net")
const crypto = require("crypto")
const fs = require("fs")
const policy = __VWS_POLICY__
const socketPath = "/captain/vws/control.sock"

preDeployFunction = function (app, spec) {
    return new Promise((resolve, reject) => {
        const task = spec.TaskTemplate.ContainerSpec
        const refs = (task.Secrets || []).filter(s => s.File.Name === policy.file)
        const values = (task.Env || []).filter(s => s.startsWith(policy.key + "="))
        if (refs.length + values.length !== 1) return reject(Error("vws: ambiguous or missing binding"))
        const version = refs.length ? "s:" + refs[0].SecretID :
            "e:" + crypto.createHash("sha256").update(values[0].slice(policy.key.length+1)).digest("hex")
        const socket = net.createConnection(socketPath)
        let data = ""
        socket.setTimeout(150000, () => socket.destroy(Error("timeout")))
        socket.on("connect", () => socket.write("gate " + policy.app + " " + version + "\n"))
        socket.on("data", chunk => {data += chunk})
        socket.on("end", () => {
            if (data.trim() === "allow") resolve(spec)
            else reject(Error("vws: rollout blocked"))
        })
        socket.on("error", () => {
            if (policy.allowOffline) {
                try {
                    const saved = JSON.parse(fs.readFileSync("/captain/vws/" + policy.app + ".json"))
                    if (saved.binding === version && saved.until > Date.now()) return resolve(spec)
                } catch {}
            }
            reject(Error("vws: helper unavailable"))
        })
    })
}
