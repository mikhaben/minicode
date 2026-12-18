Bike Repair Notes
=================

Keep these notes next to the workbench. A blank line starts a new paragraph.

Tools first. *Tyre levers*, **a pump**, and a `15 mm` spanner. Things that
always go missing:

  * the valve cap
  * the patch glue
  * the small hex key

Checking the chain --- or anything greasy --- happens last, after the
wheels are back on.

> If the tyre keeps going flat,
> look inside it for a thorn.
>
> A second flat in the same place
> usually means the rim tape moved.

Brake pads wear in 2--3 seasons. Mark the date on the box... and keep
the receipt. Unicode is fine too: ✓



Fixing a Puncture
-----------------

The usual order:

 1. remove the wheel
 2. lever off one side of the tyre
 3. pull out the tube

Inflate the tube and listen for the hiss (or hold it near water to see
bubbles). A shell snippet for the parts log:

    # append today's repair
    echo "$(date +%F) tube patch" >> parts.log

Fenced blocks work as well, with or without a language:

~~~
wheel: front
pressure: 4.5 bar
~~~

The pressure helper, with highlighting:

~~~python
import math
# Convert bar to psi for the old gauge.
def to_psi(bar):
    # (rounded to one decimal)
    return round(bar * 14.5038, 1)
print(to_psi(4.5))
~~~



### Seasonal Check ###

Before spring rides:

 1. Clean the drivetrain:

      * chain
      * cassette
      * chainrings

 2. Check the cables.

 3. Adjust the gears with this routine:

        shift to the smallest cog
        set the limit screw
        tension the cable
        shift up one cog at a time
        turn the barrel adjuster half a turn
        repeat until it runs quietly

    Do not over-tighten the limit screw.

The list items above line up on four-space indents, including that last
line, which belongs to step 3.

See the [maintenance guide](https://bikes.example/guide), the [parts
list](parts.html), and the [puncture
section](#fixing-a-puncture). One more thing [^tape].

[^tape]: Rim tape is cheap; replace it when in doubt.

Parts in the drawer:

Part           Count  Size          Colour
------------- ------  ------------  ------------
Inner tube         3  700x28        black
Brake pad          4  road          grey
Cable              2  1.1 mm        silver

Table: What is left in the parts drawer.

Longer cells need the multi-line form:

---------  -----------------------
Symptom    Likely cause
---------  -----------------------
clicking   A stiff link, a loose
           pedal or a dry
           bottom bracket.

rubbing    A bent rotor or a
           brake pad that sits
           too close.
---------  -----------------------

Section break.

***

Terms used here:

bead
  : The edge of the tyre that holds the rim.

cassette
  : The stack of rear cogs.

derailleur
  : Moves the chain between the "cogs".

Each definition sits under its term, indented.

A line block keeps its spacing:

| Pump to four bar
|   then check the bead
| and ride

A photo of the setup:

![workbench](workbench.jpg "The bench by the window")

Gear ratio: $r = t_f / t_r$. On its own line:

$$d = \pi D \cdot r$$

Literal punctuation needs a backslash: \`chain\`, \*cog\*, \_tyre\_.

| Job | Minutes |
| --------- | ------- |
| Puncture | 20 |
| Brake pads | 15 |

- [x] Patch the rear tube
- [ ] Order new cables
- [ ] Oil the chain

<!-- notes for the workshop wall -->
