use philoop_engine::pact::{lang, spec::PluginBundle};

// The DSL emits writable parameters. Change the JSON returned by
// pact_describe too, keeping its byte length (and Wasm offsets) intact.
pub fn bundle(source: &str, key: &str) -> PluginBundle {
    let mut core = lang::compile(source).unwrap();
    let old = serde_json::to_vec(&core.manifest).unwrap();
    let offset = core.wasm.windows(old.len()).position(|w| w == old).unwrap();
    core.manifest
        .params
        .iter_mut()
        .find(|p| p.key == key)
        .unwrap()
        .readonly = true;
    let mut new = serde_json::to_vec(&core.manifest).unwrap();
    new.push(b' ');
    core.wasm[offset..offset + old.len()].copy_from_slice(&new);
    PluginBundle::from_wasm(core.manifest, &core.wasm).unwrap()
}
