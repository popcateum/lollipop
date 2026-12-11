<script lang="ts">
  let { live = false }: { live?: boolean } = $props();
</script>

<div class="topology" class:live aria-hidden="true">
  <div class="connections"><i></i><i></i><i></i></div>
  {#each [0, 1] as side}
    <div class="stack" class:right={side === 1}>
      <div class="layer bottom"></div><div class="layer middle"></div><div class="layer top"></div>
    </div>
  {/each}
</div>

<style>
  .topology{position:relative; width:clamp(210px,38vw,520px);height:100%;flex:none;overflow:hidden;
    background:radial-gradient(ellipse at 50% 75%,#b349d214,transparent 70%);
    mask-image:linear-gradient(90deg,transparent,#000 7%,#000 98%,transparent)}
  .topology:before{content:"";position:absolute;inset:-10%;background-image:radial-gradient(#b686c855 .8px,transparent 1px);
    background-size:16px 16px;mask-image:radial-gradient(ellipse at center,#000,transparent 73%);transform:skewY(-5deg)}
  .stack{position:absolute;width:24%;height:64%;top:20%;left:12%}
  .stack.right{left:auto;right:11%}
  .layer{position:absolute;left:0;width:100%;height:58%;border-radius:6px;
    background:linear-gradient(145deg,#25122f,#492951);border:1.2px solid #cf8cdb;
    transform:rotate(-26deg) skewX(38deg) scale(.86,.8);box-shadow:-4px 5px 0 -2px #28142f,-5px 6px 0 -2px #ad76bb,0 6px 12px #b467cb21}
  .layer.bottom{top:40%}.layer.middle{top:21%}.layer.top{top:2%;background:
    radial-gradient(#c892d966 .8px,transparent 1px) 0 0/7px 7px,linear-gradient(120deg,#301c3c,#513353)}
  .connections{position:absolute;top:36%;left:30%;right:29%;height:28%;display:flex;flex-direction:column;justify-content:space-between}
  .connections i{display:block;width:100%;height:1px;background:linear-gradient(90deg,#aa73b0,#d2a1db,#a568b2);position:relative}
  .connections i:before,.connections i:after{content:"";position:absolute;background:#da9ce3;width:5px;height:5px;border-radius:50%;top:-2px;left:37%;box-shadow:0 0 7px #e88bf2}
  .connections i:after{left:72%;background:#b2a6ba}.connections i:nth-child(2):before{left:49%}.connections i:nth-child(3):after{left:61%}
  .live .connections i:after{background:#8eeac4;box-shadow:0 0 8px #7ff2be}
  @media(max-width:720px){.topology{width:32%;min-width:150px}}
  @media(max-width:540px){.topology{width:120px;min-width:0;opacity:.7}.stack{top:27%;height:48%}}
</style>
