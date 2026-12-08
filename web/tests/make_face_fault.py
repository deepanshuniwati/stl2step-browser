"""Make a box with a 0.6 mm bump on its top face.

The bump is the face-fault fixture: the exact box STEP is judged against the
plain box mesh, so the bump's top face stands 0.6 mm off the mesh and must be
named by `face_off`, not only by the percentiles.
"""

from pathlib import Path

from OCP.BRepAlgoAPI import BRepAlgoAPI_Fuse
from OCP.BRepPrimAPI import BRepPrimAPI_MakeBox
from OCP.STEPControl import STEPControl_AsIs, STEPControl_Writer
from OCP.gp import gp_Pnt

OUT = Path("output/playwright")
OUT.mkdir(parents=True, exist_ok=True)

base = BRepPrimAPI_MakeBox(gp_Pnt(-20, -15, -10), 40, 30, 20).Shape()
bump = BRepPrimAPI_MakeBox(gp_Pnt(-5, -5, 10), 10, 10, 0.6).Shape()
fused = BRepAlgoAPI_Fuse(base, bump)
fused.Build()
writer = STEPControl_Writer()
writer.Transfer(fused.Shape(), STEPControl_AsIs)
assert writer.Write(str(OUT / "face-fault.step"))
print("wrote face-fault.step")
