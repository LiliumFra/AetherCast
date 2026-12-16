// SPDX-License-Identifier: GPL-3.0-only
//! CPU reference compositor for opaque SDR BGRA canvases. Straight alpha input.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum SceneError { Layout, Limit }
pub struct Layer<'a>{
    pub bgra:&'a [u8],pub width:usize,pub height:usize,pub stride:usize,
    pub x:i32,pub y:i32,pub target_width:usize,pub target_height:usize,
    pub opacity:u8,
}
fn dimensions(w:usize,h:usize)->bool{(1..=7680).contains(&w)&&(1..=4320).contains(&h)}
/// Composite back-to-front, clipped to the canvas. Nearest-neighbor sampling
/// is a deterministic reference, not the final GPU filter.
pub fn compose(width:usize,height:usize,background:[u8;3],layers:&[Layer<'_>],out:&mut Vec<u8>)->Result<(),SceneError>{
    if !dimensions(width,height)||layers.len()>32{return Err(SceneError::Limit)}
    for l in layers{
        if !dimensions(l.width,l.height)||!dimensions(l.target_width,l.target_height){return Err(SceneError::Limit)}
        let row=l.width*4;
        let required=l.stride.checked_mul(l.height-1).and_then(|n|n.checked_add(row)).ok_or(SceneError::Layout)?;
        if l.stride<row||l.bgra.len()<required{return Err(SceneError::Layout)}
    }
    out.resize(width*height*4,0);
    for p in out.chunks_exact_mut(4){p.copy_from_slice(&[background[0],background[1],background[2],255])}
    for l in layers{
        // A hidden layer still passed the same layout validation above.
        if l.opacity==0{continue}
        let x=i64::from(l.x);let y=i64::from(l.y);
        let x0=x.max(0).min(width as i64);let x1=(x+l.target_width as i64).max(0).min(width as i64);
        let y0=y.max(0).min(height as i64);let y1=(y+l.target_height as i64).max(0).min(height as i64);
        for dy in y0..y1{
            let sy=(dy-y) as usize*l.height/l.target_height;
            for dx in x0..x1{
                let sx=(dx-x) as usize*l.width/l.target_width;
                let src=sy*l.stride+sx*4;let dst=(dy as usize*width+dx as usize)*4;
                let alpha=(u32::from(l.bgra[src+3])*u32::from(l.opacity)+127)/255;
                for c in 0..3{
                    out[dst+c]=((u32::from(l.bgra[src+c])*alpha+u32::from(out[dst+c])*(255-alpha)+127)/255) as u8;
                }
            }
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn hidden_layer_leaves_canvas_unchanged_but_is_still_validated(){
        let pixel=[71,32,93,255];
        let hidden=Layer{bgra:&pixel,width:1,height:1,stride:4,x:0,y:0,
            target_width:2,target_height:2,opacity:0};
        let mut out=Vec::new();
        compose(2,2,[1,2,3],std::slice::from_ref(&hidden),&mut out).unwrap();
        assert_eq!(out,[1,2,3,255].repeat(4));
        let before=out.clone();
        let malformed=Layer{stride:0,..hidden};
        assert_eq!(compose(2,2,[4,5,6],&[malformed],&mut out),Err(SceneError::Layout));
        assert_eq!(out,before);
    }

    #[test]
    fn clipped_scaled_layers_blend_in_order(){
        let red=[0,0,255,255];let blue=[255,0,0,128];
        let layers=[Layer{bgra:&red,width:1,height:1,stride:4,x:-1,y:0,target_width:2,target_height:1,opacity:255},
            Layer{bgra:&blue,width:1,height:1,stride:4,x:0,y:0,target_width:1,target_height:1,opacity:255}];
        let mut out=Vec::new();compose(2,1,[0,0,0],&layers,&mut out).unwrap();
        assert_eq!(out,[128,0,127,255,0,0,0,255]);
        let invalid=Layer{stride:3,..layers[0]};
        assert!(compose(2,1,[0,0,0],&[invalid],&mut out).is_err());
    }
}
