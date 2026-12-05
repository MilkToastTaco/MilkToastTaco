# Game3D Radio

The Game3D Walkie Talkie uses the shared Rust radio network and channel data.
Buy one from the **P** Shop for **$130**, move it into an active inventory
slot, and choose **Turn On Walkie Talkie** from the **X** Radial Menu.

The radio window lets you select a band and channel, see its tuned frequency,
and send text messages. Type a message and press **Enter** or choose **Send**
to transmit it over the radio network. Other powered radios on the same
channel can receive the transmission when they are in range. The frequency
activity graph spikes while messages are being transmitted or received.

Closing the window leaves the radio powered on. Reopen it from the radial menu;
choose **Turn Off Walkie Talkie** in the window to power the radio down.
Recent chat fades away after the duration configured under **F3** >
**Notifications** > **Walkie Talkie message time**.

Radio bands, channels, frequencies and signal behavior use the existing
`data/radio.xml` definitions. Radio chat is temporary and is not included in
save files.
