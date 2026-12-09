# GZ8c (card 1833), B4 of GZ8-REPORT.md: amdgpu's VRAM lost counter and last GPUVM fault of
# a render node, read-only queries through libdrm_amdgpu.
#   python3 -I vramlost.py /dev/dri/renderD129
import ctypes, os, sys
lib = ctypes.CDLL("libdrm_amdgpu.so.1")
lib.amdgpu_get_marketing_name.restype = ctypes.c_char_p
node = sys.argv[1]
assert node in ("/dev/dri/renderD129", "/dev/dri/renderD130")
fd = os.open(node, os.O_RDWR)
maj, mn, dev = ctypes.c_uint32(), ctypes.c_uint32(), ctypes.c_void_p()
assert lib.amdgpu_device_initialize(fd, ctypes.byref(maj), ctypes.byref(mn), ctypes.byref(dev)) == 0
print(node, lib.amdgpu_get_marketing_name(dev))
v = ctypes.c_uint32()
print("vram_lost_counter rc", lib.amdgpu_query_info(dev, 0x1F, 4, ctypes.byref(v)), "value", v.value)
class F(ctypes.Structure):
    _fields_ = [("addr", ctypes.c_uint64), ("status", ctypes.c_uint32), ("vmhub", ctypes.c_uint32)]
f = F()
print("gpuvm_fault rc", lib.amdgpu_query_info(dev, 0x24, ctypes.sizeof(f), ctypes.byref(f)), hex(f.addr), hex(f.status), f.vmhub)
lib.amdgpu_device_deinitialize(dev)
