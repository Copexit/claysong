"""Execute both admission gates and FSR's HDR callback for the scene buffer's formats: the RGBA16F scene (a mod asks for it
with Native HDR, vk_menu.h scene_rgba16f) taken by the engines that take it, and the game's B10G11R11 always."""
import argparse
from pathlib import Path
import subprocess
import tempfile

RUN_ALL_ARGS = ['--cxx', '{cxx}']
ROOT = Path(__file__).resolve().parents[1]


def function(text, signature):
    start = text.index(signature)
    end = text.index('{', start)+1
    depth = 1
    while depth:
        depth += (text[end] == '{')-(text[end] == '}')
        end += 1
    return text[start:end]


def main():
    p = argparse.ArgumentParser()
    p.add_argument('--cxx', default='g++')
    p.add_argument('--source', type=Path, default=ROOT)
    a = p.parse_args()
    temporal = (a.source/'gpu/vk/vk_temporal.cpp').read_text(encoding='utf-8')
    independent = (a.source/'gpu/vk/vk_fsr3_inputs.cpp').read_text(encoding='utf-8')
    fsr = (a.source/'gpu/vk/vk_fsr3.cpp').read_text(encoding='utf-8')
    code = r'''
#include <cassert>
#include <cstdlib>
#include <initializer_list>
#include "gpu/vk/upscaler_rows.h"
namespace ur=mkwvk::upscaler_rows;
namespace upscaler_rows=mkwvk::upscaler_rows;
using VkFormat=int;
constexpr int VK_FORMAT_B10G11R11_UFLOAT_PACK32=122,VK_FORMAT_R16G16B16A16_SFLOAT=97;
struct {int framegen=0;} opts;
int mode=ur::GAME,fg=0;
bool rgba_scene=false;
bool scene_rgba16f(){return rgba_scene;}
int temporal_mode(){return mode;}
bool temporal_off(){return mode==ur::OFF;}
namespace fsr3fi {int frames_wanted(){return fg;}}
/* HDR_CALLBACK */
/* TEMPORAL */
namespace independent {
/* INDEPENDENT */
}
int main(){
 for(bool scene:{false,true}){
  rgba_scene=scene;
  assert(chain_hdr()==scene);
  for(mode=0;mode<ur::kUpscalers;++mode)for(int in:{0,44,97,122})for(int out:{0,44,97,122}){
   const bool rgba=scene && (mode==ur::OFF || ur::takes_rgba16f_scene(mode));
   assert(temporal_scene_format(in)==(in==122 || (rgba && in==97)));
   assert(temporal_colour_pair(in,out)==((in==122 && out==122)||(rgba && in==97 && out==97)));
   for(int multiplier:{0,1,2,3,8})for(int wanted:{0,1}){
    opts.framegen=multiplier;fg=wanted;
    // (any multiplier and Auto: frames_wanted says whether Frame generation is on and asks for FSR)
    const bool fi_rgba=scene && wanted;
    assert(independent::scene_format(in)==(in==122 || (fi_rgba && in==97)));
    assert(independent::colour_pair(in,out)==(in==out && (in==122 || (fi_rgba && in==97))));
   }
  }
 }
}
'''
    code = code.replace('/* HDR_CALLBACK */', function(fsr, 'bool chain_hdr('))
    code = code.replace('/* TEMPORAL */', '\n'.join(function(temporal, s) for s in
                        ['bool temporal_scene_format(', 'bool temporal_colour_pair(']))
    code = code.replace('/* INDEPENDENT */', '\n'.join(function(independent, s) for s in
                        ['bool scene_format(', 'bool colour_pair(']))
    with tempfile.TemporaryDirectory(prefix='rgba16f-scene-default-') as folder:
        cpp, exe = Path(folder)/'test.cpp', Path(folder)/'test.exe'
        cpp.write_text(code, encoding='utf-8')
        subprocess.run([a.cxx, '-std=c++20', '-O2', '-Wall', '-Wextra', '-Werror',
                        '-I'+str(a.source), str(cpp), '-o', str(exe)], check=True)
        subprocess.run([str(exe)], check=True)
    print('RGBA16F scene: both gates, the FSR HDR callback, the formats and frame generation\'s pass')


if __name__ == '__main__':
    main()
