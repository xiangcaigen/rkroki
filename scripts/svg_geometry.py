"""Common SVG traversal in accumulated coordinates."""
import math
import re

def walk_svg(root, observer=None):
    assert root.tag.endswith('}svg')
    left,top,w,h=map(float,root.attrib['viewBox'].split())
    if w<=0 or h<=0: raise ValueError('invalid canvas')
    labels=[]
    def mul(m,n):
        a,b,c,d,e,f=m
        u,v,r,s,x,y=n
        return a*u+c*v,b*u+d*v,a*r+c*s,b*r+d*s,a*x+c*y+e,b*x+d*y+f
    def visit(el, mat):
        for op,args in re.findall(r'(\w+)\s*\(([^)]+)\)',el.get('transform','')):
            values=list(map(float,re.findall(r'[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?',args)))
            x=values[0]
            y=values[1] if len(values)>1 else 0
            if op=='translate': t=(1,0,0,1,x,y)
            elif op=='scale': t=(x,0,0,y if len(values)>1 else x,0,0)
            elif op=='matrix': t=values
            elif op=='rotate':
                cs,sn=math.cos(math.radians(x)),math.sin(math.radians(x))
                u,v=values[1:] if len(values)==3 else (0,0)
                t=(cs,sn,-sn,cs,u-u*cs+v*sn,v-u*sn-v*cs)
            elif op in ('skewX','skewY'):
                z=math.tan(math.radians(x))
                t=(1,0,z,1,0,0) if op=='skewX' else (1,z,0,1,0,0)
            else: raise ValueError(op)
            mat=mul(mat,t)
        if observer is not None:
            observer(el, mat)
        if el.tag.endswith('}text'):
            text=' '.join(''.join(el.itertext()).split())
            a,b,c,d,e,f=mat
            x,y=float(el.get('x','0')),float(el.get('y','0'))
            if text: labels.append((text,(a*x+c*y+e-left)/w,(b*x+d*y+f-top)/h))
        for child in el: visit(child,mat)
    visit(root,(1,0,0,1,0,0))
    return labels

