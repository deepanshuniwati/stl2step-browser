import subprocess
import sys

import OCP
from OCP.BRepCheck import BRepCheck_Analyzer
from OCP.BRepPrimAPI import BRepPrimAPI_MakeBox
from OCP.IFSelect import IFSelect_RetDone
from OCP.STEPControl import STEPControl_AsIs, STEPControl_Reader, STEPControl_Writer
from OCP.TopAbs import TopAbs_SOLID
from OCP.TopExp import TopExp_Explorer

shape = BRepPrimAPI_MakeBox(40, 30, 20).Shape()
writer = STEPControl_Writer()
assert writer.Transfer(shape, STEPControl_AsIs) == IFSelect_RetDone
assert writer.Write("/smoke.step") == IFSelect_RetDone
reader = STEPControl_Reader()
assert reader.ReadFile("/smoke.step") == IFSelect_RetDone
assert reader.TransferRoots() == 1
readback = reader.OneShape()
solids = TopExp_Explorer(readback, TopAbs_SOLID)
assert solids.More() and BRepCheck_Analyzer(readback).IsValid()
solids.Next()
assert not solids.More()
try:
    subprocess.run([sys.executable, "-c", "pass"], check=True)
except (NotImplementedError, OSError) as error:
    process = f"Desktop child process unavailable ({type(error).__name__}: {error})"
else:
    process = "Desktop child process available"

f"PASS: Python {sys.version.split()[0]}, OCP {OCP.__version__}, STEP write/read, one valid solid. {process}."
