# Delayed feedback networks

Use `batch::network::run(&layout, callback)` for offline f64 feedback inside a kernel. Send the same layout with `action: "network_plan"` to `philoop-render request FILE` to inspect scheduling without DSP.

~~~json
{"action":"network_plan","frames":48000,"block":4096,
 "nodes":[["tap",2,[["echo","tap",21600]]]]}
~~~

Each node is a name, channel count and ordered list of ports. Each port is a local name, upstream name and nonnegative delay in frames. Every cycle needs a positive delay. The minimum delay bounds the processing block. The callback receives the node ID, absolute frame range and immutable planar inputs with silence before zero. Return one vector of finite samples per output channel. Capture any other inputs or state explicitly. See [Glass Orchard](../examples/glass/space.rs) for alternating feedback, convolution and cross-channel returns, and [the partition test](../core/tests/author.rs) for an independent impulse sequence.
