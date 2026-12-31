# Run a worker with Rust threads

Extend the [first Cargo application](getting-started.md#create-a-source-project) with a worker that receives three values and a stop command, returns a sum, and exits cleanly. The lesson uses Rust `std` only and prepares you to implement a component that can process work independently.

## Run the worker in your application

Replace `../hello/src/main.rs` from [Your first application](getting-started.md#create-a-source-project) with this complete program:

<!-- tutorial:worker-source -->
```rust
use std::error::Error;
use std::io;
use std::sync::mpsc;
use std::thread;

#[derive(Debug)]
enum Event {
    Add(u32),
    Stop,
}

fn process(inbox: std::sync::mpsc::Receiver<Event>) -> u64 {
    let mut total = 0;
    for event in inbox {
        match event {
            Event::Add(value) => total += u64::from(value),
            Event::Stop => break,
        }
    }
    total
}

fn main() -> Result<(), Box<dyn Error>> {
    let (sender, inbox) = mpsc::sync_channel(4);
    let worker = thread::Builder::new()
        .name("counter".into())
        .stack_size(32 * 1024)
        .spawn(move || process(inbox))?;

    let delivery = (|| -> Result<(), mpsc::SendError<Event>> {
        for value in [1, 2, 3] {
            sender.send(Event::Add(value))?;
        }
        sender.send(Event::Stop)
    })();

    // Also let the worker finish if sending a command failed.
    drop(sender);
    let total = worker
        .join()
        .map_err(|_| io::Error::other("counter worker panicked"))?;
    delivery?;
    println!("Processed total: {total}");
    Ok(())
}
```

Keep your manifest unchanged. From your application directory, run the program on your computer.

```sh
cargo run
```

You should see `Processed total: 6`. To run the same worker on NuttX, complete the [target setup](firmware.md#prepare-ubuntu) and build it from the same application directory.

```sh
cargo nxrs build --target esp32s3_qemu_mock
```

Start QEMU with the command in [Building for NuttX](firmware.md#boot-qemu). The binary and shell command remain `hello`, but now execute the worker:

```text
nsh> hello
Processed total: 6
nsh> echo $?
0
```

The program sends three values, requests stop, and joins the worker before printing the result. It closes the sender even if delivery fails. The requested worker stack is 32 KiB; measure the stack use before selecting an allocation for a deployed application.

Here, blocking `send` runs in top-level orchestration while the worker keeps consuming. The worker does not synchronously wait for a reply from its caller. This makes the small example's progress dependency easy to inspect. A production owner handling events should not wait indefinitely for another owner's queue to become writable.

The checked-in source has tests for stop and disconnect behavior. Run these from the SDK checkout:

```sh
cargo test --manifest-path website/examples/basic-firmware/Cargo.toml --all-targets
```

[Build a controller](controller.md) adds a capability output and an explicit completion ticket to this progression. It also demonstrates shutdown by closing the only sender, so an occupied command inbox does not need another slot for a stop message.


See [Services and concurrency](services.md) for the design rationale and delivery contracts.
