// The programs of bits.py. A case is `// case NAME KIND TODO...`, then its function `FN`. What stands before the first
// function is in front of each. KIND: `k` a kernel, `r[FORMAT][xSAMPLES]` a fragment program and the pixel format of its
// target (125 is rgba32float, 115 rgba16float), `b` a kernel with an imageblock.
// TODO: `OP:CHANGE[~OTHER]` changes each instruction OP of the program, one after the other, and compares the result with
// that of the case as compiled, or of the case OTHER. CHANGE: `N` flips bit N, `A=V` and `A..B=V` set bits, `+` joins.
// `helpers` flips the bit that ends the helper pixels in each instruction that can have it.
struct V { float4 at [[position]]; float4 v; float4 w [[center_no_perspective]]; float4 c [[centroid_perspective]]; float4 s [[sample_perspective]]; float f [[flat]]; int3 fi [[flat]]; };
// As V, without the input that makes a program run for each sample.
struct U { float4 at [[position]]; float4 v; float4 w [[center_no_perspective]]; float4 c [[centroid_perspective]]; float f [[flat]]; int3 fi [[flat]]; };
vertex V vs(uint i [[vertex_id]]) { float2 c=i==0?float2(-0.93,-0.9):i==1?float2(0.95,-0.41):float2(-0.21,0.89); float q=i==1?2.5:1; return {float4(c*q,0,q),float4(c*0.5+0.5,c.x*c.y,i),float4(c,c.y*2,i)*1.5,float4(c,c.x*3,i)*1.5,float4(c,c.x*2,i)*1.5,float(i)+0.75,int3(i,7,9)+int(i)}; }
constexpr sampler sl(filter::linear, mip_filter::linear, address::repeat);
struct S { half4 c; half4 d; half4 e; half4 f; };
#define BLOCK(WRITE) kernel void FN(imageblock<S,imageblock_layout_explicit> ib, texture2d<half,access::write> o [[texture(1)]], ushort2 p [[thread_position_in_threadgroup]], uint2 g [[threadgroup_position_in_grid]]) { threadgroup_imageblock S *s=ib.data(p); half k=p.x+p.y*32; s->c=half4(1,2,3,k); s->d=half4(5,6,7,k); s->e=half4(9,10,11,k); s->f=half4(13,14,15,k); threadgroup_barrier(mem_flags::mem_threadgroup_imageblock); if (all(p==0)) { WRITE; } }
constant uint X[16]={0,0x80000000,0x3f800000,0xbf800000,0x3f000000,0xbf000000,0x40000000,0xc0400000,0x7f800000,0xff800000,0x7fc00000,0x00000001,0x80000001,0x7f7fffff,0x3f800001,0x3f7fffff};
constant uint Y[24]={0,0x80000000,0x3f800000,0xbf800000,0x40000000,0xc0000000,0x40400000,0xc0400000,0x3f000000,0xbf000000,0x40200000,0x7f800000,0xff800000,0x7fc00000,0x00000001,0x80000001,0x7f7fffff,0x4b800001,0x4b7fffff,0x4affffff,0xffc00000,0x4b000001,0xcb7fffff,0x3f800001};
constant uint Z[6]={0x40a00000,0xc0e00000,0x7fc00000,0x7f800000,0,0x00000001};
uint one_nan(uint u) { return (u&0x7fffffff)>0x7f800000?0x7fc00000:u; }

// ---- Bits that change a value ----

// case half k hmul:27 hmul:39 hadd:27 hadd:39 hfma:27 hfma:39 hfma:51
kernel void FN(device const half2 *a [[buffer(0)]], device half4 *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { half2 x=a[i],y=a[(i*7+1)&65535],z=a[(i*13+5)&65535]; o[i]=half4(x.x*y.x, x.y+y.x, fma(x.x,y.y,z.x), fma(x.y,y.x,z.y)); }

// case satsrc k hmul:27 hmul:39 hadd:27 hadd:39 hfma:27 hfma:39 hfma:51
// The compiler sets the clamp bits here.
kernel void FN(device const half2 *a [[buffer(0)]], device half4 *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { half2 x=a[i],y=a[(i*7+1)&65535],z=a[(i*13+5)&65535]; o[i]=half4(x.x*saturate(y.x), saturate(x.y)+y.x, fma(saturate(x.x),y.y,z.x), fma(x.y,y.x,saturate(z.y))); }

// case satmods k hmul:39 hadd:39
kernel void FN(device const half2 *a [[buffer(0)]], device half4 *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { half2 x=a[i],y=a[(i*7+1)&65535]; o[i]=half4(x.x*saturate(-y.x), x.y-saturate(y.x), x.x+saturate(abs(y.y)), x.y-saturate(-abs(y.y))); }

// case clamp_plain k hmul:27~clamp_rule hmul:39~clamp_rule
// All 65,536 halves times one, with each of the two sources clamped.
kernel void FN(device const half *a [[buffer(0)]], device ushort *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { half one=as_type<half>(ushort(0x3c00+(as_type<ushort>(a[4])&0))); o[i]=as_type<ushort>(as_type<half>(ushort(i))*(one*(as_type<ushort>(a[4])==0x1234?2.0h:1.0h))); }

// case clamp_neg k hmul:27~clamp_neg_rule hmul:39~clamp_neg_rule
kernel void FN(device const half *a [[buffer(0)]], device ushort *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { half one=as_type<ushort>(a[4])==0x1234?2.0h:1.0h; o[i]=as_type<ushort>(-as_type<half>(ushort(i))*one); }

// case clamp_neg_abs k hmul:27~clamp_zero_rule hmul:39~clamp_zero_rule
kernel void FN(device const half *a [[buffer(0)]], device ushort *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { half one=as_type<ushort>(a[4])==0x1234?2.0h:1.0h; o[i]=as_type<ushort>(-abs(as_type<half>(ushort(i)))*one); }

// case clamp_abs k hmul:27~clamp_abs_rule hmul:39~clamp_abs_rule
kernel void FN(device const half *a [[buffer(0)]], device ushort *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { half one=as_type<ushort>(a[4])==0x1234?2.0h:1.0h; o[i]=as_type<ushort>(abs(as_type<half>(ushort(i)))*one); }

// case clamp_rule k
kernel void FN(device ushort *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { ushort u=i; o[i]=(u&0x8000)||(u&0x7fff)>0x7c00?0:u>0x3c00?0x3c00:u; }

// case clamp_neg_rule k
kernel void FN(device ushort *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { ushort u=i^0x8000; o[i]=(u&0x8000)||(u&0x7fff)>0x7c00?0:u>0x3c00?0x3c00:u; }

// case clamp_zero_rule k
kernel void FN(device ushort *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { o[i]=0; }

// case clamp_abs_rule k
kernel void FN(device ushort *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { ushort u=i&0x7fff; o[i]=u>0x7c00?0:u>0x3c00?0x3c00:u; }

// case clamp_uniform k hadd:27~clamp_uniform_rule hadd:39~clamp_uniform_rule
// A source out of a uniform register.
kernel void FN(device const half *a [[buffer(0)]], device half *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { half u=as_type<ushort>(a[4])==0x1234?2.0h:3.5h,x=a[i]; o[i]=x+u; }

// case clamp_uniform_rule k
kernel void FN(device const half *a [[buffer(0)]], device half *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { half u=as_type<ushort>(a[4])==0x1234?2.0h:3.5h,x=a[i]; o[i]=x+saturate(u); }

// case pow_float k ffma:52
// The compiler sets the bit here and in the next.
kernel void FN(device const float *a [[buffer(0)]], device float *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { float x=a[i],y=a[(i*7+1)&65535]; o[i]=pow(x,y); }

// case pow_half k ffma:52
kernel void FN(device const half *a [[buffer(0)]], device half *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { half x=a[i],y=a[(i*7+1)&65535]; o[i]=pow(x,y); }

// case pow_powr k ffma:52
kernel void FN(device const float *a [[buffer(0)]], device float *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { float x=a[i],y=a[(i*7+1)&65535]; o[i]=powr(x,y); }

// case pow_table k ffma:52~pow_rule
// 16 by 24 by 6 values against the rule of `Tx::power`, in whole numbers.
kernel void FN(device const float *a [[buffer(0)]], device uint *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { if (i<2304) { float x=as_type<float>(X[i&15]),y=as_type<float>(Y[(i>>4)%24]),z=as_type<float>(Z[(i>>4)/24]); o[i]=one_nan(as_type<uint>(fma(x,y,z))); } }

// case pow_rule k
kernel void FN(device const float *a [[buffer(0)]], device uint *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { if (i<2304) { uint x=X[i&15],y=Y[(i>>4)%24],z=Z[(i>>4)/24],p=x&0x7fffffff,q=y&0x7fffffff,e=q>>23,r=z;
  bool nan=p>0x7f800000, whole=e>=150||(e>=127&&!(q&((1u<<(150-e))-1))), odd=whole&&e<=150&&((q&0x7fffff|0x800000)>>(150-e)&1);
  if (x==0x3f800000||q<0x800000||(x==0xbf800000&&q==0x7f800000)) r=0x3f800000; else if (y==0x3f800000&&!nan) r=x;
  else if (x>>31&&!nan) r=e<255&&!whole&&p>=0x800000&&p<0x7f800000?0x7fc00000:odd?z^0x80000000:z;
  o[i]=one_nan(r&0x7f800000?r:r&0x80000000); } }

// case div_half k fmul:47
// The compiler sets the bit here.
kernel void FN(device const half2 *a [[buffer(0)]], device half4 *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { half2 x=as_type<half2>(i),y=as_type<half2>(i*2654435761u); o[i]=half4(x.x/y.x, y.y/x.x, x.x/3.0h, 1.0h/x.x); }

// case tie k fmul:47~tie_rule
// Products next to the middle of two halves.
kernel void FN(device const float *a [[buffer(0)]], device half *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { uint n=1024+(i*389u)%1024, Y=1024+(i*617u>>3)%1024; ulong num=ulong(2*n+1)*4096u*1024u; uint X=uint(num/Y)+(i%9)-4; uint q=(X&0x7fffff)|(i&1024?0xbf800000u:0x3f800000u); if (X<(1u<<23)||X>=(1u<<24)) q=0; float x=as_type<float>(q); half y=as_type<half>(ushort(0x3c00+Y-1024)); o[i]=y*half(x); }

// case tie_rule k
kernel void FN(device const float *a [[buffer(0)]], device ushort *o [[buffer(1)]], uint i [[thread_position_in_grid]]) { uint n=1024+(i*389u)%1024, Y=1024+(i*617u>>3)%1024; ulong num=ulong(2*n+1)*4096u*1024u; uint X=uint(num/Y)+(i%9)-4; if (X<(1u<<23)||X>=(1u<<24)) { o[i]=0; return; }
  ulong P=ulong(X)*Y; uint s=P>>34?11:10, m=uint(P>>s), r=uint(P)&((1u<<s)-1), h=1u<<(s-1); m+=r>h||(r==h&&m&1); m&=~1u;
  uint v=m>>13; r=m&8191; v+=r>4096||(r==4096&&v&1); o[i]=(i&1024?0x8000:0)+((s+5)<<10)+v-1024; }

// case blk_c b imgwblk:67..68=0+9..14=0+56..57=0~blk_c imgwblk:67..68=0+9..14=8+56..57=0~blk_d imgwblk:67..68=3+9..14=8+56..57=0~blk_d
// The field as the offset: 0 is the first member of S, 8 the second.
BLOCK(o.write(ib.slice(s->c), g*32))

// case blk_d b
BLOCK(o.write(ib.slice(s->d), g*32))

// case blk_size b imgwblk:67..68=0+9..14=8+56..57=0~blk_d imgwblk:67..68=0+9..14=8+56..57=0
// Without bit 68 the size is that of the block.
BLOCK(o.write(ib.slice(s->d,ushort2(8,5)), g*32))

// ---- Bits that change no value ----

// case help_and r helpers
fragment float4 FN(U v [[stage_in]], float4 t [[color(0)]]) { uint4 u=as_type<uint4>(t); return as_type<float4>(uint4(u.x&u.y,u.y&u.z,u.z&u.w,u.w&u.x)); }

// case help_andn r helpers
fragment float4 FN(U v [[stage_in]], float4 t [[color(0)]]) { uint4 u=as_type<uint4>(t); return as_type<float4>(uint4(~u.x&u.y,~u.y&u.z,~u.z&u.w,~u.w&u.x)); }

// case help_hadd r115 helpers
fragment half4 FN(U v [[stage_in]], half4 t [[color(0)]]) { return t+t.yzwx; }

// case help_hmul r115 helpers
fragment half4 FN(U v [[stage_in]], half4 t [[color(0)]]) { return t*t.yzwx; }

// case help_hfma r115 helpers
fragment half4 FN(U v [[stage_in]], half4 t [[color(0)]]) { return fma(t,t.yzwx,t.zwxy); }

// case help_fadd r helpers
fragment float4 FN(U v [[stage_in]], float4 t [[color(0)]]) { return t+t.yzwx; }

// case help_ffma r helpers
fragment float4 FN(U v [[stage_in]], float4 t [[color(0)]]) { return fma(t,t.yzwx,t.zwxy); }

// case help_floor r helpers
fragment float4 FN(U v [[stage_in]], float4 t [[color(0)]]) { return floor(t); }

// case help_icsel r helpers
fragment float4 FN(U v [[stage_in]], float4 t [[color(0)]]) { uint4 u=as_type<uint4>(t); return select(t,t.yzwx,u>u.zwxy); }

// case help_fcsel r helpers
fragment float4 FN(U v [[stage_in]], float4 t [[color(0)]]) { return select(t,t.yzwx,t>t.zwxy); }

// case help_mov r helpers
fragment float4 FN(U v [[stage_in]], float4 t [[color(0)]]) { return t.wzyx; }

// case help_ldimm16 r115 helpers
fragment half4 FN(U v [[stage_in]], half4 t [[color(0)]]) { return half4(0.123h,t.x,t.y,0.77h); }

// case help_dvd r115 helpers
fragment half4 FN(U v [[stage_in]], half4 t [[color(0)]]) { return t/t.yzwx; }

// case help_shuf r helpers
fragment float4 FN(U v [[stage_in]], uint q [[thread_index_in_quadgroup]]) { float x=v.v.x*v.v.y; return float4(quad_shuffle(x,ushort(q^1)),x,0,1); }

// case help_shr rx4 helpers
fragment float4 FN(U v [[stage_in]], float4 t [[color(0)]]) { uint4 u=as_type<uint4>(t); return float4(u.x>>7,u.y&u.x,u.z&~u.y,u.w); }

// case help_place r helpers
fragment float4 FN(U v [[stage_in]], float4 t [[color(0)]]) { return float4(t.x+v.at.x,t.y,v.at.y,uint(v.at.x)); }

// case help_derivative r helpers
fragment float4 FN(U v [[stage_in]]) { float a=v.v.x*v.v.y; float b=sin(a*9)+v.v.z; float d=dfdx(b); return float4(d*v.v.w,d+a,fma(d,a,b),1/d); }

// case before_float r helpers
// The bit in front of a derivative or a sample: the pixels of the edge change.
fragment float4 FN(U v [[stage_in]]) { float a=v.v.x*v.v.y+v.v.z; float b=fma(a,v.v.x,1.5f)+a; uint c=as_type<uint>(b)&0xfffffff0u; float e=as_type<float>(c)>a?b:a; e=floor(e*50)*0.02+1/e; return float4(dfdx(e),dfdy(e),e,1); }

// case before_half r helpers
fragment float4 FN(U v [[stage_in]]) { half a=half(v.v.x)*half(v.v.y)+half(v.v.z); half b=fma(a,half(v.v.x),half(v.v.w))+a; return float4(dfdx(b*a),dfdy(b),b,1); }

// case before_sample r helpers
fragment float4 FN(U v [[stage_in]], texture2d<float> t [[texture(0)]]) { float4 c=t.sample(sl,v.v.xy*3); return float4(t.sample(sl,c.xy*2).xy,dfdx(c.x),1); }

// case elide_plain r iter:46 iter:22
fragment float4 FN(U v [[stage_in]]) { return v.v; }

// case elide_no_perspective r iter:46 iter:22
fragment float4 FN(U v [[stage_in]]) { return v.w; }

// case elide_centroid rx4 iter:46 iter:22
fragment float4 FN(U v [[stage_in]]) { return v.c; }

// case elide_clamped r iter:46 iter:22
fragment float4 FN(U v [[stage_in]]) { return saturate(v.w); }

// case elide_sampled r iter:46 iter:22
fragment float4 FN(U v [[stage_in]], texture2d<float> t [[texture(0)]]) { return t.sample(sl,v.v.xy); }

// case elide_product r iter:46 ldcf:46
fragment float4 FN(U v [[stage_in]]) { return v.v*v.w+v.f; }

// case elide_flat r iter:46 ldcf:46
fragment float4 FN(U v [[stage_in]]) { return float4(float3(v.fi),v.f); }

// case elide_discard r iter:46 ldcf:46
fragment float4 FN(U v [[stage_in]]) { if (v.v.x<0.4) discard_fragment(); return v.v*v.w+v.f; }

// case elide_derivative r iter:46 ldcf:46
fragment float4 FN(U v [[stage_in]]) { return dfdx(v.v)+dfdy(v.w)+v.f; }

// case elide_each_sample rx4 iter:46 ldcf:46
fragment float4 FN(V v [[stage_in]]) { return v.v+v.s*v.w+v.c+v.f; }

// case smpf_lod r smpf:30 smpf:46
fragment float4 FN(U v [[stage_in]], texture2d<float> t [[texture(0)]]) { float l=fract(v.at.x*0.37+v.at.y*0.61)*6; float4 a=t.sample(sl,v.v.xy*3,level(l)); float4 b=t.sample(sl,v.v.yx*2,level(l)); return a*b+l; }

// case smpf_offset r smpf:86
fragment float4 FN(U v [[stage_in]], texture2d<float> t [[texture(0)]]) { int2 q=int2(uint2(v.at.xy)&7)-3; float4 a=t.sample(sl,v.v.xy*3,q),b=t.sample(sl,v.v.yx*2,q); return a*b+float(q.x)+float(q.y)*16; }

// case smpf_plain r smpf:30 smpf:46 smpf:86
fragment float4 FN(U v [[stage_in]], texture2d<float> t [[texture(0)]]) { return t.sample(sl,v.v.xy); }

// case load_pixel r load:26 load:46
fragment float4 FN(U v [[stage_in]], constant float4 *a [[buffer(0)]], device float4 *o [[buffer(1)]]) { uint i=uint(v.at.x)+uint(v.at.y)*64; float4 x=a[i&4095]; o[i]=x*2; return x+a[uint(v.v.x*900)]; }

// case load_flat r load:26 load:46
fragment float4 FN(U v [[stage_in]], constant float4 *a [[buffer(0)]]) { return a[v.fi.y]+a[v.fi.x]; }

// case load_tile r load:26 load:46
fragment float4 FN(U v [[stage_in]], float4 t [[color(0)]], constant float4 *a [[buffer(0)]]) { return a[as_type<uint>(t.x)&1023]+a[uint(v.fi.x)&15]; }

// case group_float k lload:47 lstore:47
kernel void FN(device const float *a [[buffer(0)]], device float4 *o [[buffer(1)]], threadgroup float *l [[threadgroup(0)]], uint i [[thread_position_in_grid]], uint j [[thread_position_in_threadgroup]]) { l[j]=a[i]*2; threadgroup_barrier(mem_flags::mem_threadgroup); float x=l[63-j]; l[j+64]=x+j; threadgroup_barrier(mem_flags::mem_threadgroup); o[i]=float4(x,l[64+(j*5&63)],l[3],l[j]); }

// case group_half k lload:47 lstore:47
kernel void FN(device const float *a [[buffer(0)]], device float4 *o [[buffer(1)]], threadgroup half4 *l [[threadgroup(0)]], uint i [[thread_position_in_grid]], ushort j [[thread_position_in_threadgroup]]) { l[j]=half4(a[i],a[i+1],j,1); threadgroup_barrier(mem_flags::mem_threadgroup); o[i]=float4(l[63-j])*float4(l[j].wzyx); }
